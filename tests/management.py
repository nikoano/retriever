#!/usr/bin/env python3
"""Проверка Hub и двух автономных агентов через HTTPS на loopback."""

import argparse
import json
import socket
import subprocess
import sys
import tempfile
import time
import uuid
from http.client import HTTPConnection, HTTPSConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

sys.dont_write_bytecode = True
from load import HOST, isolate, retriever, ssh_count
from registry import basic
from transport import certificate


HUB, BOARD, PROXY, BRANCH, BRANCH_BOARD, SECOND, SSH = range(24940, 24947)
TOKENS = ("first-fixture-management-token", "second-fixture-management-token")
ADMIN = basic("viewer", "dashboard-test")
PRIVATE = "proxy-test-password"
TLS = dict(mode="manual", cert="hub.test.pem", key="hub.test.key")


def prepare(root, name, **config):
	d = root / name
	d.mkdir()
	for f in root.glob("hub.test.*"):
		if f.suffix in (".pem", ".key"):
			(d / f.name).write_bytes(f.read_bytes())
	(d / "config.yml").write_text(json.dumps(config))
	return d


def query(port, name="", status=200, auth=ADMIN):
	conn = HTTPConnection(HOST, port, timeout=3)
	try:
		suffix = "?instance=" + name if name else ""
		conn.request("GET", "/stats.json" + suffix, headers={"Authorization": auth})
		r = conn.getresponse()
		body = r.read().decode()
		assert r.status == status, (port, name, r.status)
		assert not any(secret in body for secret in (*TOKENS, PRIVATE, "dashboard-test", "hub.test.key", "hub.test.ca.pem"))
		if status == 200:
			return json.loads(body)
	finally:
		conn.close()


def wait_for(port, name, condition, seconds=12):
	deadline = time.monotonic() + seconds
	while time.monotonic() < deadline:
		result = query(port, name)
		row = next(i for i in result["instances"] if i["name"] == name)
		if condition(row, result):
			return result
		time.sleep(.1)
	raise TimeoutError((name, row))


def exchange(port, tls, data, expected, token=TOKENS[0], path="/v1/report"):
	conn = HTTPSConnection(HOST, port, timeout=4, context=tls)
	try:
		conn.request("POST", path, data, {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
		response = conn.getresponse()
		body = response.read()
		assert response.status == expected, (response.status, expected)
		assert b"fixture" not in body and response.getheader("Cache-Control") == "no-store"
	finally:
		conn.close()


def proxy_works():
	with socket.socket() as dest, socket.create_connection((HOST, PROXY), timeout=3) as proxy:
		dest.bind((HOST, 0))
		dest.listen()
		dest.settimeout(3)
		addr = f"{HOST}:{dest.getsockname()[1]}"
		auth = basic("reader", PRIVATE)
		proxy.sendall(f"CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\nProxy-Authorization: {auth}\r\n\r\n".encode())
		assert proxy.recv(1024).startswith(b"HTTP/1.1 200")
		with dest.accept()[0] as peer:
			peer.settimeout(3)
			data = b"traffic" * 512
			proxy.sendall(data)
			assert peer.recv(len(data), socket.MSG_WAITALL) == data


def control_probe(binary, root, tls, enabled):
	# У повторной команды свежие параметры сессии, но тот же id.
	# Иначе второй запуск мог бы отсеяться только по устаревшей ревизии.
	steps = ["role", "boot", "revision", "off", "ack-off", "duplicate", "on", "ack-on"]
	disabled, restored = str(uuid.uuid4()), str(uuid.uuid4())
	reports = []

	def verify_port(port, open_now):
		with socket.socket() as test:
			test.settimeout(1)
			assert (test.connect_ex((HOST, port)) == 0) == open_now, (port, open_now)

	def reply(path, data):
		boot = data["bootId"]
		if path == "/v1/report":
			assert not data["stopped"]
			if reports:
				assert boot == reports[-1]["bootId"]
				assert data["sequence"] > reports[-1]["sequence"]
				assert data["uptimeSecs"] >= reports[-1]["uptimeSecs"]
			reports.append(data)
			if not enabled and len(reports) == 1:
				# Команда в ответе на телеметрию недопустима даже от доверенного Hub.
				return dict(id=disabled, bootId=boot, revision=1, operation=dict(type="listener", name="aux", enabled=False))
			return None
		assert enabled and path == "/v1/control" and boot == reports[-1]["bootId"]
		step = steps.pop(0)
		caps = data["capabilities"]
		assert caps["role"] == "control" and not caps["profiles"]
		on = step not in ("ack-off", "duplicate", "on")
		assert {item["name"]: item["enabled"] for item in caps["listeners"]} == {"stable": True, "aux": on}
		verify_port(PROXY, True)
		verify_port(SECOND, on)
		if step.startswith("ack-"):
			receipt = data["receipt"]
			assert receipt["ok"] and receipt["id"] == (restored if on else disabled)
			return None
		assert data.get("receipt") is None
		job = dict(id=str(uuid.uuid4()), bootId=boot, revision=caps["revision"],
			operation=dict(type="listener", name="aux", enabled=not on))
		if step == "role":
			job["operation"] = dict(type="apply", profile="unavailable")
		elif step == "boot":
			job["bootId"] = str(uuid.uuid4())
		elif step == "revision":
			job["revision"] += 1
		else:
			job["id"] = restored if step == "on" else disabled
		return job

	class Stub(HTTPServer):
		def handle_error(self, *args):
			raise

	class Handler(BaseHTTPRequestHandler):
		def log_message(self, *args):
			pass

		def do_POST(self):
			assert self.headers["Authorization"] == f"Bearer {TOKENS[0]}"
			payload = reply(self.path, json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
			body = json.dumps(payload).encode() if payload else b""
			self.send_response(200 if payload else 204)
			self.send_header("Content-Type", "application/json")
			self.send_header("Content-Length", str(len(body)))
			self.end_headers()
			self.wfile.write(body)

	with Stub((HOST, 0), Handler) as server:
		server.socket = tls.wrap_socket(server.socket, server_side=True)
		server.timeout = .25
		agent = dict(url=f"https://{HOST}:{server.server_port}", caFile="hub.test.ca.pem",
			token=TOKENS[0], interval="1s", idleInterval="1s", allowControl=enabled, pollInterval="2s")
		if enabled:
			agent["role"] = "control"
		conf = prepare(root, "control" if enabled else "monitor", management=dict(agent=agent),
			upstreams=[dict(type="direct")], listeners=[
				dict(name="stable", type="socks5", listen=f"{HOST}:{PROXY}"),
				dict(name="aux", type="socks5", listen=f"{HOST}:{SECOND}")])
		with retriever(binary, conf, (PROXY, SECOND)):
			until = time.monotonic() + (25 if enabled else 4)
			while steps and time.monotonic() < until:
				server.handle_request()
			server.server_close()
			assert len(reports) >= 2 and (not enabled or not steps), (steps, len(reports))
			verify_port(SECOND, True)


def run(binary, root):
	tls, client = certificate(root, "hub.test")
	def board(port):
		return dict(listen=f"{HOST}:{port}", auth=dict(username="viewer", password="dashboard-test"), history="1h")
	def hub(port, *names):
		return dict(listen=f"{HOST}:{port}", tls=TLS,
			clients=[dict(name=name, token=token) for name, token in zip(names, TOKENS)])
	def agent(port, index):
		return dict(url=f"https://{HOST}:{port}", caFile="hub.test.ca.pem", via=["out"],
			token=TOKENS[index], interval="1s", idleInterval="2s", allowControl=False)
	exits = [dict(type="direct", name="out")]
	main = prepare(root, "main", management=dict(hub=hub(HUB, "office", "unseen")), dashboard=board(BOARD))
	branch = prepare(root, "branch", management=dict(agent=agent(HUB, 0), hub=hub(BRANCH, "child")),
		dashboard=board(BRANCH_BOARD), upstreams=exits,
		http=dict(listen=f"{HOST}:{PROXY}", auth=dict(username="reader", password=PRIVATE)))
	leaf = prepare(root, "leaf", management=dict(agent=agent(BRANCH, 0)),
		socks=dict(listen=f"{HOST}:{SECOND}"), upstreams=exits)
	with retriever(binary, main, (HUB, BOARD)):
		query(BOARD, "office", 401, auth=basic("viewer", TOKENS[0]))
		query(BOARD, "unknown", 404)
		initial = query(BOARD, "office")
		assert initial["current"] is None and "totals" not in initial
		assert all(i["state"] == "never" for i in initial["instances"])
		exchange(HUB, client, b"{}", 401, token="wrong-token-for-a-client")
		exchange(HUB, client, b"{}", 400)
		exchange(HUB, client, b"x" * (128 * 1024 + 1), 413)
		exchange(HUB, client, b"{}", 404, path="/v1/report?token=wrong")
		with retriever(binary, branch, (BRANCH, BRANCH_BOARD, PROXY)):
			wait_for(BOARD, "office", lambda row, _: row["state"] == "idle")
			proxy_works()
			with retriever(binary, leaf, (SECOND,)):
				leaf_data = wait_for(BRANCH_BOARD, "child", lambda row, _: row["lastSeenSecs"] is not None)
				assert leaf_data["listeners"][0]["kind"] == "socks5"
				data = wait_for(BOARD, "office", lambda _, d: d["totals"]["rx"] >= 3584)
				assert len(data["listeners"]) == 1 and data["listeners"][0]["kind"] == "http"
				assert "child" not in json.dumps(data)
				assert data["history"]["samples"] and data["upstreams"][0]["name"] == "out"
				assert data["certificates"][0]["listener"] == "hub"
				assert query(BOARD, "unseen")["current"] is None
			wait_for(BRANCH_BOARD, "child", lambda row, _: row["state"] == "offline", 3)
		wait_for(BOARD, "office", lambda row, _: row["state"] == "offline", 3)
	# Ошибка связи не препятствует ни первому запуску, ни новым подключениям.
	with retriever(binary, branch, (BRANCH, BRANCH_BOARD, PROXY)):
		proxy_works()
		with retriever(binary, main, (HUB, BOARD)):
			wait_for(BOARD, "office", lambda row, d: row["state"] in ("online", "idle") and d["totals"]["rx"] >= 3584)
		time.sleep(2.2)
		proxy_works()
		with retriever(binary, main, (HUB, BOARD)):
			wait_for(BOARD, "office", lambda row, d: row["state"] in ("online", "idle") and d["totals"]["rx"] >= 7168)

	# Тот же сервер работает как SSH-выход и Hub. В простое Agent не создаёт
	# SSH-сессию и не сбрасывает таймер после последнего TCP-запроса.
	for name in ("host", "user"):
		subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture", "-f", name],
			cwd=root, check=True, timeout=10)
	(root / "known").write_text(f"[{HOST}]:{SSH} " + (root / "host.pub").read_text())
	hub_ssh = prepare(root, "hub-ssh", management=dict(hub=hub(HUB, "office")), dashboard=board(BOARD),
		server=dict(listen=f"{HOST}:{SSH}", username="test", hostKey=str(root / "host"), authorizedKeys=str(root / "user.pub")))
	config = agent(HUB, 0)
	config.update(wakeSsh=False, idleInterval="1s")
	ssh_client = prepare(root, "ssh-client", management=dict(agent=config),
		http=dict(listen=f"{HOST}:{PROXY}", auth=dict(username="reader", password=PRIVATE)),
		upstreams=[dict(name="out", type="ssh", host=HOST, port=SSH, username="test", privateKey=str(root / "user"),
			knownHosts=str(root / "known"), pool=dict(minConnections=0, maxConnections=1, idleTimeout="3s"))])
	with retriever(binary, hub_ssh, (HUB, BOARD, SSH)), retriever(binary, ssh_client, (PROXY,)) as proc:
		time.sleep(1.3)
		assert ssh_count(proc, SSH) == 0
		assert query(BOARD, "office")["current"] is None
		proxy_works()
		wait_for(BOARD, "office", lambda row, d: row["rx"] >= 3584 and d["upstreams"][0]["ssh"]["connections"] == 1)
		wait_for(BOARD, "office", lambda row, _: row["state"] == "stale", 10)
		assert ssh_count(proc, SSH) == 0
		proxy_works()
		wait_for(BOARD, "office", lambda row, _: row["rx"] >= 7168 and row["state"] in ("online", "idle"))


	control_probe(binary, root, tls, False)
	control_probe(binary, root, tls, True)


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	binary = parser.parse_args().binary.resolve(strict=True)
	isolate()
	with tempfile.TemporaryDirectory() as work:
		run(binary, Path(work))
	print("Hub/Agent OK · HTTPS, авторизация, два уровня, графики, перезапуск, автономность, сон SSH, ограниченное управление")


if __name__ == "__main__":
	main()
