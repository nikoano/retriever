#!/usr/bin/env python3
"""Публикация и установка реальным npm. Linux, OpenSSL, только loopback и временные ключи."""

import argparse
import base64
import json
import os
import secrets
import subprocess
import sys
import tempfile
import threading
from http.client import HTTPSConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from urllib.parse import unquote

sys.dont_write_bytecode = True

from load import HOST, isolate, retriever
from transport import certificate, check

MIRROR, NPM = 24870, 24871
NAME = "@example/fixture"
VERSION = "1.0.0"
ROOT = "/repository/npm/"
ARCHIVE = f"{NAME}-{VERSION}.tgz"
TARBALL = f"{NAME}/-/{ARCHIVE}"


class Repository(BaseHTTPRequestHandler):
	def log_message(self, *args):
		pass

	def reply(self, body, mime="application/json", status=200):
		self.send_response(status)
		self.send_header("Content-Type", mime)
		self.send_header("Content-Length", str(len(body)))
		self.end_headers()
		if self.command != "HEAD":
			self.wfile.write(body)

	def authorized(self):
		if self.headers.get("Authorization") == "Bearer " + self.server.token:
			return True
		self.send_error(401)
		return False

	def do_PUT(self):
		if not self.authorized():
			return
		if unquote(self.path) != ROOT + NAME:
			self.send_error(400)
			return
		# После подмены dist.tarball длина JSON должна соответствовать новому телу.
		if "Content-Length" not in self.headers:
			self.send_error(411)
			return
		data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
		self.server.tarball = base64.b64decode(data.pop("_attachments")[ARCHIVE]["data"], validate=True)
		self.server.metadata = data
		self.reply(b'{"ok":true}', status=201)

	def do_GET(self):
		if not self.authorized():
			return
		self.server.reads.append(unquote(self.path))
		if unquote(self.path) == ROOT + NAME and self.server.metadata:
			if "If-Match" in self.headers or "If-None-Match" in self.headers:
				return self.send_error(400)
			self.reply(json.dumps(self.server.metadata).encode())
		elif unquote(self.path) == ROOT + TARBALL and self.server.tarball:
			self.reply(self.server.tarball, "application/octet-stream")
		else:
			self.send_error(404)

	do_HEAD = do_GET


def exercise(root, server, binary):
	tls, context = certificate(root, "npm.test")
	server.socket = tls.wrap_socket(server.socket, server_side=True)
	server.token = secrets.token_hex(24)
	server.reads = []
	server.metadata = server.tarball = None
	upstream = f"https://{HOST}:{server.server_port}{ROOT}"
	origin = f"https://{HOST}:{NPM}"
	(root / "config.yml").write_text(json.dumps({
		"upstreams": [{"type": "direct"}],
		"mirror": {
			"listen": f"{HOST}:{MIRROR}", "publicUrl": f"https://{HOST}:{MIRROR}",
			"tls": {"mode": "manual", "cert": "npm.test.pem", "key": "npm.test.key"},
			"auth": {"password": secrets.token_hex(24)},
			"sources": {"npm": {"fixture": {
				"url": upstream, "port": NPM, "allowedIps": [f"{HOST}/32"], "ca": "npm.test.ca.pem",
				"auth": {"mode": "passthrough"}, "push": True,
			}}},
		},
	}))
	(root / ".npmrc").write_text(f"registry={origin}/\n//{HOST}:{NPM}/:_authToken={server.token}\n")
	project = root / "project"
	project.mkdir()
	(project / "package.json").write_text(json.dumps({"name": NAME, "version": VERSION}))
	(project / "index.js").write_text("module.exports = 42;\n")
	client = root / "consumer"
	client.mkdir()
	(client / "package.json").write_text("{}")

	def npm(cwd, *args):
		env = {"PATH": os.environ["PATH"], "HOME": str(root), "NODE_EXTRA_CA_CERTS": str(root / "npm.test.ca.pem")}
		subprocess.run(["npm", "--no-update-notifier", "--fetch-retries=0", "--no-audit", "--no-fund",
			"--ignore-scripts", "--cache", str(root / f"{cwd.name}-cache"), *args],
			env=env, cwd=cwd, check=True, timeout=60)

	thread = threading.Thread(target=server.serve_forever, daemon=True)
	thread.start()
	try:
		with retriever(binary, root, [MIRROR, NPM]):
			npm(project, "publish", "--access", "public")
			check(server.metadata["versions"][VERSION]["dist"]["tarball"] == upstream + TARBALL,
				"В опубликованных метаданных остался адрес зеркала")
			for method in ("GET", "HEAD"):
				for key, value, expected in [
					("If-Match", '"old"', 412), ("If-Match", "*", 200),
					("If-None-Match", "*", 304), ("If-None-Match", '"old"', 200),
				]:
					conn = HTTPSConnection(HOST, NPM, context=context, timeout=10)
					try:
						headers = {"Authorization": "Bearer " + server.token, key: value}
						conn.request(method, "/" + NAME, headers=headers)
						res = conn.getresponse()
						check(res.status == expected, f"{method} {key} {value}: {res.status}")
						body = res.read()
						check(bool(body) == (expected == 200 and method == "GET"), "Неверное тело ответа")
					finally:
						conn.close()
			npm(client, "install", f"{NAME}@{VERSION}")
			check(ROOT + NAME in server.reads and ROOT + TARBALL in server.reads, "Не было чтения индекса и архива")
			lock = json.loads((client / "package-lock.json").read_text())
			check(lock["packages"][f"node_modules/{NAME}"]["resolved"] == origin + "/" + TARBALL,
				"Клиент получил ссылку в обход зеркала")
			check((client / "node_modules" / NAME / "index.js").read_bytes() == (project / "index.js").read_bytes(),
				"Изменилось содержимое архива")
	finally:
		server.shutdown()
		thread.join()


if __name__ == "__main__":
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	executable = parser.parse_args().binary.resolve(strict=True)
	isolate()
	with tempfile.TemporaryDirectory() as work, HTTPServer((HOST, 0), Repository) as registry:
		exercise(Path(work), registry, executable)
	print("npm OK · публикация и установка пакета через зеркало")
