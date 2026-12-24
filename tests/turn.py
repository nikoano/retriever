#!/usr/bin/env python3
"""UDP через настоящий coturn на loopback. Нужны Linux с /proc, OpenSSL и turnserver."""

import argparse
import json
import os
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack, contextmanager
from pathlib import Path

if __name__ == "__main__":
	sys.dont_write_bytecode = True

from load import BLOCK, HOST, MIB, isolate
from transport import certificate, check, peak_kib

MODES = ("udp", "tcp", "tls")
TURN = "127.0.0.2"
ENV = {"TOKIO_WORKER_THREADS": "2"}
PASSWORD = "local-coturn-fixture"


@contextmanager
def process(root, args, ready, env, log=subprocess.DEVNULL):
	p = subprocess.Popen(args, cwd=root, env=env, stdout=log, stderr=log)
	try:
		deadline = time.monotonic() + 10
		while not ready():
			check(p.poll() is None and time.monotonic() < deadline, f"Не запустился {args[0]}")
			time.sleep(.02)
		yield p
		check(p.poll() is None, f"{args[0]} аварийно завершился")
	finally:
		p.terminate()
		try:
			p.wait(timeout=3)
		except subprocess.TimeoutExpired:
			p.kill()
			p.wait()


def coturn(root, turnserver, port, mode):
	# Разрешать обращения к loopback можно только на изолированном стенде.
	check({name for _, name in socket.if_nameindex()} == {"lo"}, "Нужна изоляция сети")
	command = [turnserver, "-n", "-L", TURN, "-E", TURN, "-m", "1", "-a", "-r", "turn.test",
		"-u", f"user:{PASSWORD}", "--allow-loopback-peers", "--no-tcp-relay", "--no-rfc5780",
		"--no-dtls", "--no-cli", "--pidfile=turn.pid", "--userdb=turn.db", "-l", "stdout"]
	if mode == "tls":
		command += ["--no-tcp", "--no-udp", f"--tls-listening-port={port}",
			"--cert=turn.test.pem", "--pkey=turn.test.key"]
	else:
		command += ["--no-tls", "-p", str(port), "--no-tcp" if mode == "udp" else "--no-udp"]
	table = Path("/proc/net/udp" if mode == "udp" else "/proc/net/tcp")
	state = "07" if mode == "udp" else "0A"
	address = f"{int.from_bytes(socket.inet_aton(TURN), sys.byteorder):08X}:{port:04X}"

	def ready():
		return any(line.split()[1] == address and line.split()[3] == state
			for line in table.read_text().splitlines()[1:])

	return process(root, command, ready, {"LD_LIBRARY_PATH": os.environ.get("LD_LIBRARY_PATH", "")})


@contextmanager
def retriever(root, binary, listener, accepted=True):
	config = root / (listener["name"] + ".yaml")
	config.write_text(json.dumps({"listeners": [listener]}))

	def check_log(action, output):
		key = listener.get("turnRelay", listener)["privateKeyContent"]
		check(all(s.encode() not in output for s in (key, PASSWORD)), f"Секрет в выводе {action}")

	def probe(action):
		command = subprocess.run([binary, action, "-c", config], cwd=root, env=ENV,
			capture_output=True, timeout=25 if action == "doctor" else 5)
		check_log(action, command.stdout + command.stderr)
		check(command.returncode >= 0, f"Авария в {action}")
		return command.returncode == 0

	check(probe("check"), "Некорректная конфигурация")
	check(not probe("health"), "Порт занят до старта")
	if "turnRelay" in listener:
		check(probe("doctor") == accepted, "Неверный результат doctor при проверке TURN")
	with tempfile.TemporaryFile() as log:
		with process(root, [binary, "run", "-c", config], lambda: probe("health"), ENV, log) as p:
			yield p
			check(probe("health"), "Слушатель остановился")
		log.seek(0)
		check_log("run", log.read())
	check(not probe("health"), "Порт остался открыт после остановки")


def keypair(root, binary):
	out = subprocess.check_output([binary, "turn-keypair"], cwd=root, env=ENV, text=True, timeout=5)
	return dict(line.split("=", 1) for line in out.splitlines())


def reject(app, target, reason):
	app.send(b"denied")
	target.settimeout(1)
	try:
		target.recv(65535)
	except TimeoutError:
		return
	raise RuntimeError(f"Доставлен пакет {reason}")


def exchange(app, target, packets, wait=3):
	target.settimeout(wait)
	app.settimeout(wait)
	for data in packets:
		app.send(data)
	pending = set(packets)
	for _ in packets:
		data, addr = target.recvfrom(65535)
		check(data in pending, "Подмена или повтор запроса")
		pending.remove(data)
		target.sendto(data[::-1], addr)
	replies = {app.recv(65535)[::-1] for _ in packets}
	check(replies == set(packets), "Подмена или повтор ответа")


def invitations(root, binary, source):
	check({name for _, name in socket.if_nameindex()} == {"lo"}, "Нужна изоляция сети")
	config = root / "invitation.yaml"
	static = source["turnRelay"]
	identity = {key: static[key] for key in ("peer", "privateKeyContent", "publicKey")}
	vk = "https://vk.com/call/join/test-invite"
	telemost = "https://telemost.yandex.ru/j/12345678901234"
	legacy = dict(url="https://issuer.test/turn", ip=HOST, token="fixture-secret-for-turn", meetingLink=vk)
	hidden = (identity["privateKeyContent"], PASSWORD, legacy["token"], "test-invite", "12345678901234")

	def packets():
		# В отдельной сети нет фоновых служб. Считаем также попытки связаться с peer без TURN.
		row = next(s for s in Path("/proc/self/net/dev").read_text().splitlines() if s.strip().startswith("lo:"))
		return int(row.split(":", 1)[1].split()[9])

	def probe(document, action, accepted=False, env=ENV, overrides=()):
		config.write_text(json.dumps(document))
		args = [binary, action, "-c", config]
		for setting in overrides:
			args += ["--set", setting]
		if action == "doctor":
			args += ["--url", f"https://{HOST}:443"]
		command = subprocess.run(args, cwd=root, env=env, capture_output=True, timeout=5)
		output = command.stdout + command.stderr
		check(all(s.encode() not in output for s in hidden), f"Секрет в выводе {action}")
		check(command.returncode == (0 if accepted else 1), f"Неверный результат {action} для приглашения")
		if accepted or action in ("doctor", "run"):
			check(output.count(b"meeting provider unavailable") == 1, f"{action} должен один раз сообщить о недоступном адаптере")
			check(b"adapter is not installed" in command.stderr, f"{action} не объяснил причину отказа")
		if accepted:
			check(b"warning:" in command.stderr and b"configuration OK" in command.stdout,
				"check должен различать проверку конфига и доступность площадки")

	before = packets()
	for provider, link in [("vk", vk), ("telemost", telemost)]:
		meeting = dict(identity, provider=provider, meetingLink=link)
		udp = dict(listeners=[dict(source, turnRelay=meeting)])
		proxy = dict(http=dict(listen=source["listen"]),
			upstreams=[dict(type="http", address=f"{TURN}:3128", turnRelay=meeting)])
		for document in (udp, proxy):
			probe(document, "check", accepted=True)
			for action in ("doctor", "run", "health"):
				probe(document, action)
			section = "listeners" if document is udp else "upstreams"
			values = json.dumps(document[section]).replace(link, "${TURN_MEETING_LINK}").replace(
				identity["privateKeyContent"], "${TURN_CLIENT_PRIVATE_KEY}")
			base = {k: v for k, v in document.items() if k != section}
			env = dict(ENV, TURN_MEETING_LINK=link, TURN_CLIENT_PRIVATE_KEY=identity["privateKeyContent"])
			key = "RETR_" + section.upper()
			probe(base, "check", True, {**env, key: values})
			probe(base, "check", True, {**env, key: "[]"}, [f"{section}={values}"])
	for invalid in [
		dict(identity, provider="vk"),
		dict(identity, meetingLink=vk),
		dict(identity, provider="unknown", meetingLink=vk),
		dict(identity, provider=vk, meetingLink=vk),
		dict(identity, provider="vk", meetingLink=telemost),
		dict(identity, provider="telemost", meetingLink=vk),
		dict(identity, provider="vk", meetingLink="https://vk.com.invalid/call/join/test-invite"),
		dict(identity, address=static["address"], credentials=legacy),
		dict(static, credentials=legacy),
		dict(static, provider="vk", meetingLink=vk),
	]:
		probe(dict(listeners=[dict(source, turnRelay=invalid)]), "check")
	check(packets() == before, "Клиент отправил пакет при недоступном адаптере")


def benchmark(app, target):
	# У coturn 4.6.1 очередь UDP → TCP ограничена 32 КиБ. При потере части
	# пропадает вся датаграмма, поэтому для 65 507 байт учитываем потери отдельно.
	lost = 0
	samples = 10
	for i in range(samples):
		try:
			exchange(app, target, [BLOCK[i:i+65507]], wait=1)
		except TimeoutError:
			lost += 1
	check(lost < samples, "Потеряны все датаграммы по 65 507 байт")
	latency = []
	for i in range(40):
		start = time.monotonic()
		exchange(app, target, [BLOCK[i:i+64]])
		latency.append(1000 * (time.monotonic() - start))
	start = time.monotonic()
	for i in range(0, 512, 8):
		exchange(app, target, [j.to_bytes(2, "big") + BLOCK[:1022] for j in range(i, i + 8)])
	elapsed = time.monotonic() - start
	return dict(max_size=65507, max_size_sent=samples, max_size_lost=lost,
		median_ms=statistics.median(latency), p95_ms=statistics.quantiles(latency, n=20, method="inclusive")[-1],
		bytes=MIB, seconds=elapsed, mib_s=1 / elapsed)


def run(root, binary, turnserver, mode):
	def udp():
		sock = socket.socket(type=socket.SOCK_DGRAM)
		sock.bind((HOST, 0))
		return sock

	with udp() as target, udp() as app, ExitStack() as services:
		kind = socket.SOCK_DGRAM if mode == "udp" else socket.SOCK_STREAM
		with udp() as client, udp() as receiver, socket.socket(type=kind) as edge:
			edge.bind((TURN, 0))
			port = edge.getsockname()[1]
			local = client.getsockname()
			peer = f"{HOST}:{receiver.getsockname()[1]}"
		client, server, other = (keypair(root, binary) for _ in range(3))
		relay = dict(address=f"turn.test:{port}", ip=TURN, transport=mode, auth=dict(username="user", password=PASSWORD),
			peer=peer, privateKeyContent=client["TURN_PRIVATE_KEY"], publicKey=server["TURN_PUBLIC_KEY"])
		if mode == "tls":
			certificate(root, "turn.test")
			relay["caFile"] = "turn.test.ca.pem"
		sink = dict(type="turnServer", name="receiver", listen=peer, protocol="udp",
			target=f"{HOST}:{target.getsockname()[1]}", privateKeyContent=server["TURN_PRIVATE_KEY"],
			publicKey=client["TURN_PUBLIC_KEY"])
		source = dict(type="turnUdp", name="udp", listen=f"{HOST}:{local[1]}", turnRelay=relay)
		app.connect(local)
		if mode == "udp":
			invitations(root, binary, source)
		with coturn(root, turnserver, port, mode):
			receiver = services.enter_context(retriever(root, binary, sink))
			for field, key in (("publicKey", "TURN_PUBLIC_KEY"), ("privateKeyContent", "TURN_PRIVATE_KEY")):
				with retriever(root, binary, dict(source, turnRelay={**relay, field: other[key]}), accepted=False):
					reject(app, target, f"при неверном {field}")
			sender = services.enter_context(retriever(root, binary, source))
			for size in (0, 1, 1200, 1400, 16000):
				exchange(app, target, [BLOCK[:size]], wait=12)
			stats = benchmark(app, target)
		reject(app, target, "в обход остановленного TURN")
		start = time.monotonic()
		with coturn(root, turnserver, port, mode):
			while True:
				try:
					exchange(app, target, [b"recovery"], wait=.5)
					break
				except TimeoutError:
					check(time.monotonic() - start < 40, "Нет связи после перезапуска TURN")
			return dict(mode=mode, recovery_s=time.monotonic() - start,
				client_peak_kib=peak_kib(sender), server_peak_kib=peak_kib(receiver), **stats)


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	parser.add_argument("--turnserver", type=Path, default=shutil.which("turnserver"))
	parser.add_argument("--mode", choices=MODES, action="append")
	args = parser.parse_args()
	if not args.turnserver:
		parser.error("Укажите путь к turnserver из coturn")
	binary, turnserver = args.binary.resolve(strict=True), args.turnserver.resolve(strict=True)
	isolate()
	signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
	results = []
	for mode in args.mode or MODES:
		print(f"TURN · {mode}", file=sys.stderr)
		with tempfile.TemporaryDirectory(prefix="retriever-turn-") as directory:
			results.append(run(Path(directory), binary, turnserver, mode))
	with tempfile.TemporaryDirectory(prefix="retriever-turn-") as directory:
		version = subprocess.check_output([binary, "version"], cwd=directory, env=ENV, text=True, timeout=5).strip()
	print(json.dumps(dict(version=version, results=results), indent=2))


if __name__ == "__main__":
	main()
