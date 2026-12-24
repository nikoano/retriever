#!/usr/bin/env python3
"""Локальная нагрузка на HTTP CONNECT, SSH и прогретый кеш OCI. См. tests/load.md."""

import argparse
import asyncio
import base64
import hashlib
import http.client
import json
import os
import secrets
import signal
import socket
import socketserver
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, closing, contextmanager
from pathlib import Path

HOST = "127.0.0.1"
MIB = 1024**2
LAYER = 56_210_578
BLOCK = hashlib.shake_256(b"Retriever load test").digest(65536)
TIMEOUT = 45


def isolate():
	# Даже при несовместимом формате кеша запрос к реестру не должен уйти в сеть.
	if {name for _, name in socket.if_nameindex()} == {"lo"}:
		return
	os.execvp("unshare", [
		"unshare", "--net", "--map-root-user", "sh", "-ec",
		'ip link set lo up && exec "$@"', "load", sys.executable, *sys.argv,
	])


def payload(size):
	blocks, tail = divmod(size, len(BLOCK))
	for _ in range(blocks):
		yield BLOCK
	if tail:
		yield BLOCK[:tail]


def digest(size):
	h = hashlib.sha256()
	for chunk in payload(size):
		h.update(chunk)
	return h.hexdigest()


def seed_cache(root, sha):
	# Формат retriever-v1 из src/cache.rs. Host используется только в ключе кеша.
	path = f"/retriever/load/blobs/sha256:{sha}"
	key = hashlib.sha256(f"https://quay.io/v2{path}\n*/*".encode()).hexdigest()
	headers = [
		["content-type", "application/octet-stream"], ["content-length", str(LAYER)],
		["docker-content-digest", f"sha256:{sha}"], ["accept-ranges", "bytes"],
	]
	cache = root / "cache" / "retriever-v1"
	cache.mkdir(parents=True)
	with (cache / key).open("wb") as file:
		file.write((json.dumps(headers, separators=(",", ":")) + "\n").encode())
		file.writelines(payload(LAYER))
	return "/v2/quay.io" + path


class Source(socketserver.StreamRequestHandler):
	def handle(self):
		self.connection.settimeout(TIMEOUT)
		size = int.from_bytes(self.rfile.read(4), "big")
		if size in (MIB, 8 * MIB, 1024 * MIB):
			for chunk in payload(size):
				self.connection.sendall(chunk)


class Server(socketserver.ThreadingTCPServer):
	request_queue_size = 64
	daemon_threads = True


def configure(root, ssh, proxy, mirror):
	for key in ("host", "client"):
		subprocess.run([
			"ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "load", "-f", key,
		], cwd=root, check=True, timeout=10)
	public = (root / "host.pub").read_text()
	(root / "known").write_text(f"[{HOST}]:{ssh} {public}")
	password = secrets.token_hex(16)
	(root / "config.yml").write_text(f"""server:
  listen: {HOST}:{ssh}
  username: load
  hostKey: host
  authorizedKeys: client.pub
http:
  listen: {HOST}:{proxy}
mirror:
  listen: {HOST}:{mirror}
  publicUrl: http://{HOST}:{mirror}
  auth: {{password: '{password}'}}
cache: {{enabled: true, directory: cache, maxSize: 64MiB}}
upstreams:
  - type: ssh
    host: {HOST}
    port: {ssh}
    username: load
    privateKey: client
    knownHosts: known
    pool: {{minConnections: 0, maxConnections: 4, targetChannelsPerConnection: 4, idleTimeout: 5s}}
""")
	return "Basic " + base64.b64encode(f"reader:{password}".encode()).decode()


@contextmanager
def retriever(binary, root, ports):
	# Ограничение относится только к дочернему процессу. Генератору доступны все ядра.
	affinity = os.sched_getaffinity(0)
	try:
		os.sched_setaffinity(0, {min(affinity)})
		process = subprocess.Popen([binary, "run", "-c", "config.yml"], cwd=root,
			env={}, stdout=sys.stderr)
	finally:
		os.sched_setaffinity(0, affinity)
	try:
		deadline = time.monotonic() + 10
		for port in ports:
			while True:
				if process.poll() is not None:
					raise RuntimeError(f"Retriever exited with status {process.returncode}")
				try:
					socket.create_connection((HOST, port), timeout=1).close()
					break
				except ConnectionRefusedError:
					if time.monotonic() > deadline:
						raise TimeoutError(f"Retriever failed to listen on port {port}")
					time.sleep(.02)
		yield Path(f"/proc/{process.pid}")
	finally:
		process.terminate()
		try:
			process.wait(timeout=3)
		except subprocess.TimeoutExpired:
			process.kill()
			process.wait()


def ssh_count(proc, port):
	endpoint = f"{int.from_bytes(socket.inet_aton(HOST), sys.byteorder):08X}:{port:04X}"
	with (proc / "net/tcp").open() as table:
		# При изменении таблицы между чтениями procfs один сокет может встретиться повторно.
		return len({(row[1], row[9]) for row in map(str.split, table)
			if row[2] == endpoint and row[3] == "01"})


def monitor(proc, port, stop):
	peak = 0
	while not stop.wait(.5):
		peak = max(peak, ssh_count(proc, port))
	return peak


def idle_stats(proc, ssh, root, peak):
	time.sleep(8)
	connections = ssh_count(proc, ssh)
	if connections or not 1 <= peak <= 4:
		raise RuntimeError(f"SSH connections: peak={peak}, idle={connections}")
	stats = {}
	for line in (proc / "status").read_text().splitlines():
		if line.startswith(("VmHWM:", "VmRSS:")):
			key, value, _ = line.split()
			stats[key[:-1]] = int(value)
	return {
		"peak_rss_kib": stats["VmHWM"], "idle_rss_kib": stats["VmRSS"],
		"idle_fds": len(list((proc / "fd").iterdir())),
		"ssh_peak_sampled": peak, "ssh_after_8s": connections,
		"cache_bytes": sum(p.stat().st_size for p in (root / "cache").rglob("*") if p.is_file()),
	}


def verify(read, size, expected):
	h = hashlib.sha256()
	received = 0
	while chunk := read(256 * 1024):
		h.update(chunk)
		received += len(chunk)
	if received != size or h.hexdigest() != expected:
		raise ValueError(f"Expected {size} bytes SHA-256 {expected}, got {received} {h.hexdigest()}")


def transfer(proxy, source, size, expected):
	with closing(http.client.HTTPConnection(HOST, proxy, timeout=TIMEOUT)) as conn:
		conn.set_tunnel(HOST, source)
		conn.connect()
		conn.sock.sendall(size.to_bytes(4, "big"))
		verify(conn.sock.recv, size, expected)


def cached(mirror, auth, path, sha):
	with closing(http.client.HTTPConnection(HOST, mirror, timeout=TIMEOUT)) as conn:
		conn.request("GET", path, headers={"Accept": "*/*", "Authorization": auth})
		with conn.getresponse() as response:
			if response.status != 200 or response.getheader("Age") is None:
				raise ValueError(f"Expected cached layer, HTTP {response.status}")
			verify(response.read, LAYER, sha)


async def short_requests(proxy, mirror, auth, smoke):
	target = f"{HOST}:{mirror}"
	connect = f"CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n".encode()
	request = (
		f"GET /v2/ HTTP/1.1\r\nHost: {target}\r\n"
		f"Authorization: {auth}\r\nConnection: close\r\n\r\n"
	).encode()
	rounds, clients, count = (1, 4, 5) if smoke else (10, 16, 100)

	async def ping():
		reader, writer = await asyncio.open_connection(HOST, proxy)
		try:
			writer.write(connect)
			answer = await reader.readuntil(b"\r\n\r\n")
			if not answer.startswith(b"HTTP/1.1 200 "):
				raise ValueError(f"CONNECT: {answer.splitlines()[0]!r}")
			writer.write(request)
			headers, _, body = (await reader.read()).partition(b"\r\n\r\n")
			if not headers.startswith(b"HTTP/1.1 200 ") or body != b"{}":
				raise ValueError("Invalid /v2/ response")
		finally:
			writer.close()
			await writer.wait_closed()

	async def client():
		for _ in range(count):
			await asyncio.wait_for(ping(), TIMEOUT)

	start = time.monotonic()
	for _ in range(rounds):
		await asyncio.gather(*(client() for _ in range(clients)))
	elapsed = time.monotonic() - start
	total = rounds * clients * count
	return {"requests": total, "seconds": elapsed, "rps": total / elapsed}


def parallel(fetch, readers, count, download, clients, transfers):
	cancel = threading.Event()

	def worker(call, times):
		durations = []
		for _ in range(times):
			if cancel.is_set():
				break
			start = time.monotonic()
			call()
			durations.append(time.monotonic() - start)
		return durations

	def summary(times):
		result = {"count": len(times), "median_ms": statistics.median(times) * 1000}
		if len(times) >= 20:
			result["p95_ms"] = statistics.quantiles(times, n=20)[18] * 1000
		return result

	start = time.monotonic()
	with ThreadPoolExecutor(readers + clients) as pool:
		reads = [pool.submit(worker, fetch, count) for _ in range(readers)]
		jobs = [pool.submit(worker, download, transfers) for _ in range(clients)]
		try:
			cache = [t for job in reads for t in job.result()]
			ssh = [t for job in jobs for t in job.result()]
		finally:
			cancel.set()
	elapsed = time.monotonic() - start
	volume = len(cache) * LAYER + len(ssh) * MIB
	result = {"seconds": elapsed, "mib_per_s": volume / MIB / elapsed, "ssh": summary(ssh)}
	if cache:
		result["cache"] = summary(cache)
	return result


def run(binary, profile, root):
	smoke = profile == "smoke"
	large = (8 if smoke else 1024) * MIB
	sha = digest(LAYER)
	path = seed_cache(root, sha)
	small_sha = digest(MIB)
	large_sha = digest(large) if profile != "ssh-only" else None
	with ExitStack() as stack:
		server = stack.enter_context(Server((HOST, 0), Source))
		source = server.server_address[1]
		with ExitStack() as reserved:
			ports = [reserved.enter_context(socket.socket()) for _ in range(3)]
			for sock in ports:
				sock.bind((HOST, 0))
			ssh, proxy, mirror = [sock.getsockname()[1] for sock in ports]
			auth = configure(root, ssh, proxy, mirror)
		proc = stack.enter_context(retriever(binary, root, (ssh, proxy, mirror)))
		threading.Thread(target=server.serve_forever, daemon=True).start()
		stack.callback(server.shutdown)

		def read_layer():
			cached(mirror, auth, path, sha)

		def download():
			transfer(proxy, source, MIB, small_sha)

		print(f"{profile}: warm-up", file=sys.stderr)
		if profile != "ssh-only":
			read_layer()
		download()
		monitor_pool = stack.enter_context(ThreadPoolExecutor(1))
		stop = threading.Event()
		stack.callback(stop.set)
		samples = monitor_pool.submit(monitor, proc, ssh, stop)
		result = {"profile": profile}
		if profile == "ssh-only":
			print("SSH only", file=sys.stderr)
			result["ssh_only"] = parallel(read_layer, 0, 0, download, 16, 256)
		else:
			print("CONNECT + GET /v2/", file=sys.stderr)
			result["short"] = asyncio.run(short_requests(proxy, mirror, auth, smoke))
			print(f"SSH {large // MIB} MiB", file=sys.stderr)
			start = time.monotonic()
			transfer(proxy, source, large, large_sha)
			result["single"] = {"bytes": large, "seconds": time.monotonic() - start}
			print("SSH + OCI", file=sys.stderr)
			result["layer"] = {"sha256": sha, "bytes": LAYER}
			readers, reads, clients, transfers = (2, 1, 4, 4) if smoke else (4, 20, 16, 256)
			result["mixed"] = parallel(read_layer, readers, reads, download, clients, transfers)
		stop.set()
		peak = max(samples.result(), ssh_count(proc, ssh))
		print("Idle 8 s", file=sys.stderr)
		result["process"] = idle_stats(proc, ssh, root, peak)
		return result


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"),
		help="путь к бинарному файлу (по умолчанию target/release/retriever)")
	parser.add_argument("--profile", choices=["smoke", "full", "ssh-only"], default="smoke",
		help="короткая проверка (по умолчанию), полная нагрузка или только SSH")
	args = parser.parse_args()
	binary = args.binary.resolve()
	if not binary.is_file() or not os.access(binary, os.X_OK):
		parser.error(f"Executable not found: {binary}")
	isolate()
	signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
	with tempfile.TemporaryDirectory(prefix="retriever-load-") as directory:
		version = subprocess.check_output([binary, "--version"], cwd=directory, env={}, text=True, timeout=10)
	profiles = ("full", "ssh-only") if args.profile == "full" else (args.profile,)
	results = []
	for profile in profiles:
		with tempfile.TemporaryDirectory(prefix="retriever-load-") as directory:
			results.append(run(binary, profile, Path(directory)))
	print(json.dumps({"version": version.strip(), "runs": results}, indent=2))


if __name__ == "__main__":
	main()
