#!/usr/bin/env python3
"""Отдельные TLS-источники на одном порту и на разных портах. Только loopback."""

import argparse
import json
import sys
import tempfile
import threading
from http.client import HTTPConnection, HTTPSConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.dont_write_bytecode = True
from load import HOST, isolate, retriever
from registry import basic
from transport import certificate, check


MAIN, BACKEND, PUBLIC, READ, WRITE, PYPI, BLOCKED, DENIED, STATS = range(24910, 24919)
PATH = "/org/example/demo/1/demo-1.jar"
LOGIN = basic("reader", "local")
CLIENT = basic("publisher", "test")
SERVICE = basic("readonly", "remote")


class Origin(BaseHTTPRequestHandler):
	def log_message(self, *args):
		pass

	def receive(self):
		if self.headers.get("Transfer-Encoding") != "chunked":
			return self.rfile.read(int(self.headers.get("Content-Length", 0)))
		body = bytearray()
		while n := int(self.rfile.readline().strip(), 16):
			body += self.rfile.read(n)
			assert self.rfile.read(2) == b"\r\n"
		return bytes(body)

	def serve(self):
		auth = self.headers.get("Authorization")
		body = self.receive()
		self.server.events.append((self.command, self.path, auth, body))
		assert not self.headers.get("Cookie") and not self.headers.get("Proxy-Authorization")
		assert self.headers["Host"] == f"{HOST}:{BACKEND}"
		if self.path == "/repo/out":
			self.send_response(307)
			self.send_header("Location", "https://other.invalid/private")
		elif self.path == "/repo/in":
			self.send_response(302)
			self.send_header("Location", "/repo/target")
		elif self.path == "/repo/locked" and auth != CLIENT:
			self.send_response(401)
			self.send_header("WWW-Authenticate", 'Basic realm="Private"')
		else:
			self.send_response(200 if self.command in ("HEAD", "GET") else 201)
		self.send_header("Set-Cookie", "session=secret")
		self.send_header("Cache-Control", "public, max-age=3600")
		self.send_header("Content-Length", "2")
		self.end_headers()
		if self.command != "HEAD":
			self.wfile.write(b"ok")

	do_GET = do_HEAD = do_PUT = do_POST = serve


def run(binary, root):
	context, client = certificate(root, "packages.test")
	base = f"https://{HOST}:{BACKEND}"
	common = dict(url=base + "/repo/", allowedIps=[HOST + "/32"], ca="packages.test.ca.pem")
	passthrough = dict(mode="passthrough")
	sources = dict(maven=dict(
		shared=dict(common, host="packages.test", auth=dict(mode="service", username="readonly", password="remote")),
		public=dict(common, port=PUBLIC),
		read=dict(common, port=READ, auth=passthrough),
		write=dict(common, port=WRITE, push=True, auth=passthrough),
		blocked=dict(common, port=BLOCKED, allowedIps=[]),
		denied=dict(common, port=DENIED, allowedIps=["192.0.2.0/24"])),
		pypi=dict(python=dict(common, port=PYPI, auth=passthrough, uploadUrl=base + "/upload/", push=True)))
	mirror = dict(listen=f"{HOST}:{MAIN}", publicUrl=f"https://{HOST}:{MAIN}",
		auth=dict(password="local"), tls=dict(mode="manual", cert="packages.test.pem", key="packages.test.key"), sources=sources)
	cfg = dict(mirror=mirror, dashboard=dict(listen=f"{HOST}:{STATS}"), upstreams=[dict(type="direct")], cache=dict(enabled=True, directory="cache", ttl="1h"))
	(root / "config.yml").write_text(json.dumps(cfg))
	events = []
	domain = f"packages.test:{MAIN}"

	def request(port, expected, method="GET", path=PATH, auth=LOGIN, host=None, data=None):
		conn = HTTPSConnection(HOST, port, context=client, timeout=5)
		headers = {"Proxy-Authorization": "never", "Cookie": "never"}
		if auth:
			headers["Authorization"] = auth
		if host:
			headers["Host"] = host
		try:
			conn.request(method, path, data, headers)
			res = conn.getresponse()
			content = res.read()
			check(res.status == expected, f"{port} {host} {method} {path}: {res.status}, ожидался {expected}")
			assert "Set-Cookie" not in res.headers
			if expected in (200, 201):
				assert "no-store" in res.headers["Cache-Control"]
				assert content == (b"" if method == "HEAD" else b"ok")
			return res.headers
		finally:
			conn.close()

	with ThreadingHTTPServer((HOST, BACKEND), Origin) as server:
		server.socket = context.wrap_socket(server.socket, server_side=True)
		server.events = events
		thread = threading.Thread(target=server.serve_forever)
		thread.start()
		try:
			with retriever(binary, root, (MAIN, PUBLIC, READ, WRITE, PYPI, BLOCKED, DENIED, STATS)):
				request(MAIN, 401, auth=None, host=domain)
				request(MAIN, 401, auth=CLIENT, host=domain)
				request(MAIN, 421, host=f"{HOST}:{READ}")
				request(MAIN, 421, host=f"unknown.test:{MAIN}")
				request(WRITE, 421, host=domain)
				request(WRITE, 421, host=f"{HOST}:{MAIN}")
				request(WRITE, 401, "PUT", auth=None)
				request(WRITE, 405, "DELETE", auth=CLIENT)
				request(MAIN, 405, "PUT", host=domain)
				request(MAIN, 405, "PUT")
				request(READ, 405, "PUT", auth=CLIENT)
				request(WRITE, 400, path="/%2e%2e/admin", auth=CLIENT)
				request(BLOCKED, 502)
				request(DENIED, 502)
				assert events == []
				request(MAIN, 200, host=domain)
				assert events[-1] == ("GET", "/repo" + PATH, SERVICE, b"")
				request(PUBLIC, 200, "HEAD")
				assert events[-1] == ("HEAD", "/repo" + PATH, None, b"")
				request(READ, 200, path="/locked", auth=CLIENT)
				request(READ, 401, path="/locked", auth=basic("other", "bad"))
				assert events[-2][2] == CLIENT and events[-1][2] != CLIENT
				request(READ, 502, path="/out", auth=CLIENT)
				h = request(READ, 302, path="/in", auth=CLIENT)
				assert h["Location"] == f"https://{HOST}:{READ}/target"
				payload = b"retriever" * 131072
				request(WRITE, 201, "PUT", auth=CLIENT, data=payload)
				assert events[-1] == ("PUT", "/repo" + PATH, CLIENT, payload)
				request(PYPI, 201, "POST", "/", CLIENT, data=iter([payload, b"last"]))
				assert events[-1] == ("POST", "/upload/", CLIENT, payload + b"last")
				conn = HTTPConnection(HOST, STATS, timeout=5)
				try:
					conn.request("GET", "/stats.json")
					stats = json.loads(conn.getresponse().read())
				finally:
					conn.close()
				counts = {l["listen"]: l["traffic"]["total"] for l in stats["listeners"]}
				for port in (MAIN, PUBLIC, READ, WRITE, PYPI, BLOCKED, DENIED):
					check(counts.get(f"{HOST}:{port}", 0) > 0, f"Нет статистики порта {port}")
				assert "readonly" not in json.dumps(stats) and "publisher" not in json.dumps(stats)
		finally:
			server.shutdown()
			thread.join()


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	binary = parser.parse_args().binary.resolve(strict=True)
	isolate()
	with tempfile.TemporaryDirectory() as work:
		run(binary, Path(work))
	print("Источники OK · домен, порты, авторизация, кеш, ограничения сети, публикация и перенаправления")


if __name__ == "__main__":
	main()
