#!/usr/bin/env python3
"""Проверка логинов одного зеркала. Сеть ограничена loopback, все профили временные."""

import argparse
import base64
import hashlib
import http.client
import json
import os
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

HOST = "127.0.0.1"
TOOLS = ("curl", "pip", "npm", "helm", "mvn", "gradle", "docker")
PASSWORD = secrets.token_hex(16)


def encoded(user):
	return base64.b64encode(f"{user}:{PASSWORD}".encode()).decode()


def require(condition, message):
	if not condition:
		raise RuntimeError(message)


class Repository(BaseHTTPRequestHandler):
	"""Заглушка возвращает минимальные метаданные и записывает только имя тестового логина."""

	def log_message(self, *args):
		pass

	def do_GET(self):
		auth = self.headers.get("Authorization")
		users = ("reader", "pypi", "npm", "helm-a", "helm-b", "maven", "gradle")
		user = next((name for name in users if auth == "Basic " + encoded(name)), None)
		if auth == "Bearer " + PASSWORD:
			user = "Bearer"
		if user:
			self.server.seen.append((self.command, self.path, user))
		mime, body = "application/octet-stream", b"fixture"
		if self.path.endswith("/index.yaml"):
			mime, body = "application/yaml", b"apiVersion: v1\nentries: {}\n"
		elif self.path.endswith("/fixture/"):
			mime, body = "text/html", b'<html><body><a href="fixture-1.0.tar.gz">fixture-1.0.tar.gz</a></body></html>'
		elif self.path.endswith("/fixture"):
			mime = "application/json"
			body = b'{"name":"fixture","dist-tags":{"latest":"1.0.0"},"versions":{"1.0.0":{"name":"fixture","version":"1.0.0"}}}'
		elif self.path.endswith(".pom"):
			mime = "application/xml"
			body = b"<project><modelVersion>4.0.0</modelVersion><groupId>example</groupId><artifactId>parent</artifactId><version>1</version><packaging>pom</packaging></project>"
		self.send_response(200 if user else 401)
		if not user:
			self.send_header("WWW-Authenticate", 'Basic realm="Retriever"')
		self.send_header("Content-Type", mime)
		self.send_header("Content-Length", str(len(body)))
		self.end_headers()
		if self.command != "HEAD":
			self.wfile.write(body)

	do_HEAD = do_GET


def run(cmd, root, env, data="", timeout=30):
	result = subprocess.run(cmd, input=data, text=True, timeout=timeout, cwd=root,
		env=env, capture_output=True)
	require(result.returncode == 0, f"{cmd[0]} failed")


def test_clients(root, env, tools):
	with HTTPServer((HOST, 0), Repository) as server:
		host = f"{HOST}:{server.server_port}"
		url = "http://" + host
		server.seen = []
		threading.Thread(target=server.serve_forever, daemon=True).start()

		def probe(cmd, data="", expected=None):
			server.seen.clear()
			run(cmd, root, env, data, timeout=90)
			require(server.seen, f"No authenticated requests for {cmd[0]}")
			print(cmd[0], *server.seen)
			if expected:
				require({row[2] for row in server.seen} == expected, f"Unexpected username for {cmd[0]}")

		for names in (("npm", "pypi"), ("pypi", "npm"), ("reader",)):
			print("netrc", *names)
			(root / ".netrc").write_text("".join(f"machine {HOST} login {n} password {PASSWORD}\n" for n in names))
			expected = set(names) if len(names) == 1 else None
			if "curl" in tools:
				probe(["curl", "-qfsS", "--netrc", url + "/pypi/simple/fixture/"], expected=expected)
			if "pip" in tools:
				probe(["pip", "--no-input", "--disable-pip-version-check", "--no-cache-dir",
					"index", "versions", "fixture", "--index-url", url + "/pypi/simple/"], expected=expected)
		(root / ".netrc").unlink()
		if "npm" in tools:
			def view(prefix, expected):
				probe(["npm", "--no-update-notifier", "--fetch-retries=0", "view", "fixture", "version",
					"--registry", url + prefix], expected=expected)

			npmrc = root / ".npmrc"
			npmrc.write_text(f"//{host}/:_auth={encoded('npm')}\n//{host}/npm/:_auth={encoded('reader')}\n")
			view("/", {"npm"})
			view("/npm/", {"reader"})
			npmrc.write_text(f"//{host}/npm/:_auth={encoded('npm')}\n//{host}/npm/:_auth={encoded('reader')}\n")
			view("/npm/", None)
			npmrc.write_text(f"//{host}/npm/:_authToken={PASSWORD}\n")
			view("/npm/", {"Bearer"})
		if "helm" in tools:
			for name in ("helm-a", "helm-b"):
				probe(["helm", "repo", "add", name, url + "/", "--username", name, "--password-stdin"],
					PASSWORD + "\n", {name})
			probe(["helm", "repo", "update"], expected={"helm-a", "helm-b"})
		if "mvn" in tools:
			(root / "global.xml").write_text("<settings/>")
			(root / "settings.xml").write_text("<settings><servers>" + "".join(
				f"<server><id>{n}</id><username>{n}</username><password>{PASSWORD}</password></server>"
				for n in ("maven", "gradle")) + "</servers></settings>")
			for name in ("maven", "gradle"):
				(root / "pom.xml").write_text(f"""<project><modelVersion>4.0.0</modelVersion>
<parent><groupId>example</groupId><artifactId>parent</artifactId><version>1</version><relativePath/></parent>
<artifactId>child</artifactId><repositories><repository><id>{name}</id><url>{url}/</url>
<releases><checksumPolicy>ignore</checksumPolicy></releases></repository></repositories></project>""")
				probe(["mvn", "-s", "settings.xml", "-gs", "global.xml", "-B",
					f"-Dmaven.repo.local={root / name}", "validate"], expected={name})
		if "gradle" in tools:
			(root / "settings.gradle").write_text("rootProject.name='probe'")
			(root / "build.gradle").write_text("""repositories {
	['maven', 'gradle'].each { id ->
		maven {
			name = id
			url = uri(System.getenv('ORIGIN') + (project.hasProperty('split') ? "/$id/" : "/"))
			allowInsecureProtocol = true
			credentials { username = id; password = System.getenv('PASSWORD') }
			authentication { basic(BasicAuthentication) }
			metadataSources { artifact() }
			content { includeModule('example', id) }
		}
	}
}
configurations { probe }
dependencies { probe 'example:maven:1@jar'; probe 'example:gradle:1@jar' }
tasks.register('sample') { doLast { assert configurations.probe.files.size() == 2 } }
""")
			env.update(ORIGIN=url, PASSWORD=PASSWORD)
			args = ["gradle", "--no-daemon", "--max-workers=1", "-q", "--refresh-dependencies", "sample"]
			probe(args)
			probe(args + ["-Psplit"], expected={"maven", "gradle"})
			require(all(path.startswith(f"/{user}/") for _, path, user in server.seen), "Gradle path mismatch")
		server.shutdown()


def test_gateway(binary, root, env, docker):
	# Одинаковый путь у двух источников. Кеш прогревается локально, входящие запросы обрабатывает Retriever.
	path = "/org/example/demo/1/demo-1.jar"
	cache = root / "cache/retriever-v1"
	cache.mkdir(parents=True)
	for name, prefix in [("maven", "repo.maven.apache.org/maven2"), ("gradle", "plugins.gradle.org/m2")]:
		key = hashlib.sha256(f"https://{prefix}{path}\n".encode()).hexdigest()
		(cache / key).write_bytes((json.dumps([["content-length", str(len(name))]]) + "\n" + name).encode())

	with socket.socket() as reservation:
		reservation.bind((HOST, 0))
		port = reservation.getsockname()[1]
	host = f"{HOST}:{port}"
	settings = dict(RETR_MIRROR__LISTEN=host, RETR_MIRROR__AUTH__PASSWORD=PASSWORD,
		RETR_UPSTREAMS="[{type: direct}]", RETR_CACHE__ENABLED="true", RETR_CACHE__MAX_SIZE="1MiB")
	if docker:
		run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
			"-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", f"subjectAltName=IP:{HOST}",
			"-keyout", "tls.key", "-out", "tls.crt"], root, env)
		settings["RETR_MIRROR__TLS"] = "{mode: manual, cert: tls.crt, key: tls.key}"
	settings["RETR_MIRROR__PUBLIC_URL"] = ("https://" if docker else "http://") + host
	proc = subprocess.Popen([binary, "run"], env=settings, cwd=root)
	try:
		for _ in range(100):
			require(proc.poll() is None, "Retriever stopped")
			try:
				socket.create_connection((HOST, port), timeout=1).close()
				break
			except OSError:
				time.sleep(.03)

		def request(uri, user, code, body=None):
			if docker:
				import ssl
				conn = http.client.HTTPSConnection(host, context=ssl.create_default_context(cafile=root / "tls.crt"), timeout=5)
			else:
				conn = http.client.HTTPConnection(host, timeout=5)
			conn.request("GET", uri, headers={"Authorization": "Basic " + encoded(user)})
			response = conn.getresponse()
			data = response.read()
			conn.close()
			require(response.status == code and (body is None or data == body.encode()), f"Unexpected response for {user}, {uri}")

		for source in ("maven", "gradle"):
			request(path, source, 200, source)
			request("/" + source + path, "reader", 200, source)
			request("/" + source + path, "admin", 200, source)
		request(path, "unknown", 401)
		request("/gradle" + path, "maven", 400)
		request("/v2/", "npm", 403)
		print("Retriever OK")
		if docker:
			# В PATH нет системных credential helpers, а адрес Docker Engine указывает на отсутствующий сокет.
			cli = shutil.which("docker")
			profile = root / "docker"
			scope = dict(HOME=str(root), PATH=str(root), DOCKER_CONFIG=str(profile),
				DOCKER_HOST=f"unix://{root}/none.sock", SSL_CERT_FILE=str(root / "tls.crt"))
			for name in ("reader", "admin"):
				run([cli, "login", host, "--username", name, "--password-stdin"], root, scope, PASSWORD + "\n")
				entries = json.loads((profile / "config.json").read_text())["auths"]
				require(list(entries) == [host] and entries[host]["auth"] == encoded(name), "Docker config mismatch")
			print("docker auths OK")
	finally:
		proc.terminate()
		proc.wait(timeout=6)


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	parser.add_argument("--clients", nargs="+", choices=TOOLS)
	args = parser.parse_args()
	binary = args.binary.resolve()
	if not binary.is_file():
		parser.error(f"Executable not found: {binary}")
	if {name for _, name in socket.if_nameindex()} != {"lo"}:
		os.execvp("unshare", ["unshare", "--net", "--map-root-user", "sh", "-ec",
			'ip link set lo up && exec "$@"', "logins", sys.executable, *sys.argv])
	os.umask(0o077)
	tools = args.clients or [name for name in TOOLS if shutil.which(name)]
	print("Clients:", *tools)
	with tempfile.TemporaryDirectory() as d:
		root = Path(d)
		env = dict(HOME=d, PATH=os.environ["PATH"], PIP_CONFIG_FILE=os.devnull, NPM_CONFIG_GLOBALCONFIG=os.devnull,
			MAVEN_SKIP_RC="1", MAVEN_OPTS=f"-Duser.home={d}", GRADLE_OPTS=f"-Duser.home={d}",
			GRADLE_USER_HOME=f"{d}/.gradle")
		test_gateway(binary, root, env, "docker" in tools)
		test_clients(root, env, tools)


if __name__ == "__main__":
	main()
