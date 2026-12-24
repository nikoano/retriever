#!/usr/bin/env python3
"""Проверка OCI и выдачи токенов на loopback. Нужны Linux, Python 3.11+ и OpenSSL."""

import argparse
import base64
import hashlib
import json
import sys
import tempfile
import threading
from contextlib import contextmanager
from http.client import HTTPSConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

sys.dont_write_bytecode = True
from load import HOST, isolate, retriever
from transport import certificate


MAIN, WRITE, READ, SERVICE, ORIGIN = range(24900, 24905)
BASE = "/v2/team/image"
UPLOAD = BASE + "/blobs/uploads/"
TOKEN = "/.retriever/oci/token"
BEARER = "Bearer fixture-access"
MEDIA = "application/vnd.oci.image.manifest.v1+json"


def basic(user, password):
	return "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()


def digest(data):
	return "sha256:" + hashlib.sha256(data).hexdigest()


class Registry(BaseHTTPRequestHandler):
	def log_message(self, *args):
		pass

	def send(self, code, body=b"", **headers):
		self.send_response(code)
		self.send_header("Content-Length", str(len(body)))
		self.send_header("Docker-Distribution-Api-Version", "registry/2.0")
		for name, value in headers.items():
			self.send_header(name.replace("_", "-"), value)
		self.end_headers()
		if self.command != "HEAD":
			self.wfile.write(body)

	def body(self):
		if self.headers.get("Transfer-Encoding") != "chunked":
			return self.rfile.read(int(self.headers.get("Content-Length", "0")))
		parts = []
		while size := int(self.rfile.readline(), 16):
			parts.append(self.rfile.read(size))
			self.rfile.read(2)
		self.rfile.readline()
		return b"".join(parts)

	def request_oci(self):
		uri = urlsplit(self.path)
		path = uri.path
		params = parse_qs(uri.query)
		method = self.command
		auth = self.headers.get("Authorization")
		origin = f"https://{HOST}:{ORIGIN}"
		self.server.events.append((method, path))
		if path == "/auth":
			if method == "POST":
				params = parse_qs(self.body().decode())
				if params.get("username") != ["alice"] or params.get("password") != ["fixture"]:
					return self.send(401)
			elif auth != basic("alice", "fixture"):
				return self.send(401)
			if params.get("service") != ["registry"]:
				return self.send(400)
			return self.send(200, b'{"token":"fixture-access","access_token":"fixture-access","expires_in":300}',
				Content_Type="application/json")
		if auth != BEARER:
			challenge = f'Bearer realm="{origin}/auth",service="registry"'
			if path.startswith(BASE + "/"):
				rights = "pull" if method in ("HEAD", "GET") else "pull,push"
				challenge += f',scope="repository:team/image:{rights}"'
			return self.send(401, WWW_Authenticate=challenge)
		if path == "/v2/":
			return self.send(200, b"{}", Content_Type="application/json")
		if path == BASE + "/tags/list":
			if params == {"n": ["2"]}:
				return self.send(200, b'{"tags":["v1","v2"]}', Content_Type="application/json",
					Link=f'<{origin}{path}?n=2&last=v2>; rel="next"')
			if params == {"n": ["2"], "last": ["v2"]}:
				return self.send(200, b'{"tags":["v3"]}', Content_Type="application/json")
			return self.send(200, b'{"tags":[]}', Link='<?last=prior>; rel="next"')
		if path.startswith(BASE + "/referrers/"):
			return self.send(200, b'{"manifests":[]}', Content_Type="application/json",
				Link=f'<?last={digest(b"cursor")}>; rel="next"')
		if method == "POST" and path == UPLOAD:
			key = str(len(self.server.uploads))
			self.server.uploads[key] = self.body()
			return self.send(202, Location=f"{origin}{UPLOAD}{key}?_state=new", Docker_Upload_UUID=key, Range="0-0")
		if method in ("PATCH", "PUT") and path.startswith(UPLOAD):
			key = path.removeprefix(UPLOAD)
			data = self.server.uploads[key] + self.body()
			if method == "PATCH":
				if params.get("_state") != ["new"]:
					return self.send(400)
				self.server.uploads[key] = data
				return self.send(202, Location=f"{path}?_state=modified", Docker_Upload_UUID=key, Range=f"0-{len(data)-1}")
			if params.get("digest") != [digest(data)]:
				return self.send(400)
			path = f"{BASE}/blobs/{digest(data)}"
			self.server.objects[path] = data, "application/octet-stream"
			return self.send(201, Docker_Content_Digest=digest(data), Location=origin + path)
		if method == "PUT" and path.startswith(BASE + "/manifests/"):
			data = self.body()
			item = data, self.headers["Content-Type"]
			self.server.objects[path] = self.server.objects[f"{BASE}/manifests/{digest(data)}"] = item
			return self.send(201, Docker_Content_Digest=digest(data), Location=origin + path)
		if method in ("GET", "HEAD") and path in self.server.objects:
			data, media = self.server.objects[path]
			return self.send(200, data, Docker_Content_Digest=digest(data), Content_Type=media)
		self.send(404)

	do_GET = do_HEAD = do_POST = do_PATCH = do_PUT = do_DELETE = request_oci


@contextmanager
def fixture(binary, root):
	server, client = certificate(root, "registry.test")
	common = dict(url=f"https://{HOST}:{ORIGIN}", allowedIps=[HOST + "/32"], ca="registry.test.ca.pem")
	write = dict(common, port=WRITE, auth=dict(mode="passthrough"), push=True)
	read = dict(common, port=READ, auth=dict(mode="passthrough"))
	service = dict(common, port=SERVICE, auth=dict(mode="service", username="alice", password="fixture"))
	mirror = dict(listen=f"{HOST}:{MAIN}", publicUrl=f"https://{HOST}:{MAIN}",
		auth=dict(password="local"), tls=dict(mode="manual", cert="registry.test.pem", key="registry.test.key"),
		sources=dict(oci=dict(write=write, read=read, service=service)))
	config = dict(mirror=mirror, upstreams=[dict(type="direct")],
		cache=dict(enabled=True, directory="cache", maxSize="8MiB"))
	(root / "config.yml").write_text(json.dumps(config))
	with ThreadingHTTPServer((HOST, ORIGIN), Registry) as registry:
		registry.socket = server.wrap_socket(registry.socket, server_side=True)
		registry.uploads, registry.objects, registry.events = {}, {}, []
		thread = threading.Thread(target=registry.serve_forever)
		thread.start()
		try:
			with retriever(binary, root, (MAIN, WRITE, READ, SERVICE)):
				yield registry, client
		finally:
			registry.shutdown()
			thread.join()


def verify(registry, client):
	def request(method, path, status, data=None, auth=BEARER, media="application/octet-stream", port=WRITE):
		headers = {"Content-Type": media}
		if auth:
			headers["Authorization"] = auth
		conn = HTTPSConnection(HOST, port, context=client, timeout=10)
		try:
			conn.request(method, path, data, headers)
			response = conn.getresponse()
			body = response.read()
			if response.status not in (status if isinstance(status, tuple) else (status,)):
				raise AssertionError((method, path, response.status, status))
			return response.headers, body
		finally:
			conn.close()

	h, _ = request("GET", "/v2/", 401, auth=None)
	public = f"https://{HOST}:{WRITE}"
	assert h["WWW-Authenticate"] == f'Bearer realm="{public}{TOKEN}",service="registry"'
	query = "?service=registry&scope=repository:team/image:pull,push"
	_, token = request("GET", TOKEN + query, 200, auth=basic("alice", "fixture"))
	assert json.loads(token)["token"] == "fixture-access"
	form = "grant_type=password&service=registry&username=alice&password=fixture&scope=repository:team/image:pull"
	_, token = request("POST", TOKEN, 200, form, None, "application/x-www-form-urlencoded")
	assert json.loads(token)["access_token"] == "fixture-access"
	request("GET", TOKEN + query, (400, 403, 405), auth=basic("alice", "fixture"), port=READ)
	request("GET", TOKEN, (400, 403, 405), auth=basic("reader", "local"), port=SERVICE)
	request("GET", "/v2/", 200)
	for port, auth in [(READ, BEARER), (WRITE, BEARER), (SERVICE, basic("reader", "local"))]:
		path = BASE + "/tags/list"
		headers, body = request("GET", path + "?n=2", 200, port=port, auth=auth)
		assert json.loads(body)["tags"] == ["v1", "v2"]
		assert headers["Link"] == f'<{path}?n=2&last=v2>; rel="next"'
		headers, body = request("GET", headers["Link"].split(">")[0][1:], 200, port=port, auth=auth)
		assert json.loads(body)["tags"] == ["v3"] and "Link" not in headers
		headers, _ = request("HEAD", path + "?last=prior", 200, port=port, auth=auth)
		assert "Link" not in headers
	path = BASE + "/referrers/" + digest(b"image")
	headers, _ = request("GET", path + "?artifactType=application/example", 200, port=READ)
	next_url = urlsplit(headers["Link"].split(">")[0][1:])
	assert next_url.path == path and not next_url.netloc
	assert parse_qs(next_url.query) == {"last": [digest(b"cursor")], "artifactType": ["application/example"]}

	def upload_path(headers):
		url = urlsplit(headers["Location"])
		assert not url.netloc or f"{url.scheme}://{url.netloc}" == public
		return url.path + "?" + url.query

	first = bytes(range(256)) * 4096
	second = b"final"
	sha = digest(first + second)
	h, _ = request("POST", UPLOAD, 202)
	assert h["Docker-Upload-UUID"] == "0"
	h, _ = request("PATCH", upload_path(h), 202, first)
	assert h["Range"] == f"0-{len(first)-1}"
	path = upload_path(h)
	assert path.endswith("?_state=modified")
	h, _ = request("PUT", path + "&digest=" + sha, 201, second)
	assert h["Docker-Content-Digest"] == sha
	blob = BASE + "/blobs/" + sha
	manifest = BASE + "/manifests/stable"
	request("HEAD", blob, 200)
	assert request("GET", blob, 200)[1] == first + second
	request("PUT", manifest, 201, b'{"schemaVersion":2}', media=MEDIA)
	assert request("GET", manifest, 200)[1] == b'{"schemaVersion":2}'
	request("GET", blob, 401, auth=None)
	request("GET", blob, 401, auth=None, port=SERVICE)
	request("GET", blob, 200, auth=basic("reader", "local"), port=SERVICE)
	start = len(registry.events)
	for method, target, port in [
		("DELETE", manifest, WRITE), ("DELETE", blob, WRITE), ("POST", UPLOAD, READ),
		("PUT", manifest, READ), ("PATCH", path, READ),
	]:
		request(method, target, (400, 403, 405), port=port)
	assert len(registry.events) == start


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	binary = parser.parse_args().binary.resolve(strict=True)
	isolate()
	with tempfile.TemporaryDirectory() as work:
		with fixture(binary, Path(work)) as (registry, client):
			verify(registry, client)
	print("OCI OK · Bearer, OAuth, service, passthrough, push, pull, ограничения записи")


if __name__ == "__main__":
	main()
