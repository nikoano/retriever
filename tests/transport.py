#!/usr/bin/env python3
"""Изолированная проверка встроенных сайтов и HTTPS через SOCKS5. Нужны Linux, Python 3.11+ и OpenSSL."""

import argparse
import asyncio
import base64
import hashlib
import json
import math
import os
import secrets
import signal
import socket
import ssl
import statistics
import subprocess
import sys
import tempfile
import time
import uuid
from contextlib import asynccontextmanager, closing
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urljoin, urlsplit

if __name__ == "__main__":
	sys.dont_write_bytecode = True

from load import HOST, MIB, isolate

SOCKS, PROXY, ORIGIN, TARGET = 24881, 24882, 24883, 24884
NAME = "proxy.test"
THEMES = ("aggregates", "timber", "ceramics", "native-plants", "architectural-photo")
MODES = ("sites", "https", "vless", "vision", "reality", "reality-vision")
BLOCK = hashlib.shake_256(b"Retriever HTTPS round trip").digest(256 * 1024)


def check(ok, message):
	if not ok:
		raise RuntimeError(message)


def openssl(*args, data=b""):
	return subprocess.run(["openssl", *args], input=data, capture_output=True, check=True, timeout=10).stdout


def certificate(root, name):
	cert = root / f"{name}.pem"
	key = root / f"{name}.key"
	ca = root / f"{name}.ca.pem"
	ca_key = root / f"{name}.ca.key"
	extensions = root / f"{name}.ext"
	ec = ("-nodes", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1")
	openssl("req", "-x509", *ec, "-days", "1", "-subj", f"/CN={name} Test CA",
		"-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign",
		"-keyout", ca_key, "-out", ca)
	csr = openssl("req", "-new", *ec, "-subj", f"/CN={name}", "-keyout", key)
	extensions.write_text(f"subjectAltName=DNS:{name},IP:{HOST}\nbasicConstraints=critical,CA:FALSE\n"
		"keyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n")
	openssl("x509", "-req", "-days", "1", "-CA", ca, "-CAkey", ca_key, "-CAcreateserial",
		"-extfile", extensions, "-out", cert, data=csr)
	server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
	server.load_cert_chain(cert, key)
	server.minimum_version = ssl.TLSVersion.TLSv1_3
	return server, ssl.create_default_context(cafile=str(ca))


def keypair():
	# Стандартные 32-байтовые ключи X25519 из PKCS#8 и SubjectPublicKeyInfo OpenSSL.
	private = openssl("genpkey", "-algorithm", "X25519", "-outform", "DER")
	public = openssl("pkey", "-inform", "DER", "-pubout", "-outform", "DER", data=private)
	check(len(private) == 48 and len(public) == 44, "Неожиданный формат X25519")
	return [base64.urlsafe_b64encode(der[-32:]).rstrip(b"=").decode() for der in (private, public)]


class Fixture:
	def __init__(self, root, paths):
		self.root = root
		self.paths = paths
		self.uuid = str(uuid.uuid4())
		self.auth = dict(username="reader", password=secrets.token_urlsafe(24))
		self.key, self.public = keypair()
		self.sid = secrets.token_hex(8)
		self.ca = str(root / f"{NAME}.ca.pem")
		self.cert = str(root / f"{NAME}.pem")
		self.cert_key = str(root / f"{NAME}.key")
		self.tls = dict(mode="manual", cert=self.cert, key=self.cert_key)
		self.env = dict(HOME=str(root), SSL_CERT_FILE=self.ca, TOKIO_WORKER_THREADS="2", GOMAXPROCS="2")

	def retriever(self, mode, server, theme=None):
		if mode in ("https", "sites"):
			name = "http"
			config = dict(auth=self.auth)
			if server and theme:
				config["site"] = dict(theme=theme)
		else:
			name = "vless"
			config = dict(uuid=self.uuid)
			if mode in ("vision", "reality-vision"):
				config["flow"] = "xtls-rprx-vision"
		if server:
			config["listen"] = f"{HOST}:{PROXY}"
			if mode in ("reality", "reality-vision"):
				config["reality"] = dict(serverName=NAME, shortId=self.sid, privateKey=self.key,
					target=f"{HOST}:{TARGET}")
			else:
				config["tls"] = self.tls
			return {name: config, "upstreams": [dict(type="direct")]}
		config.update(type=mode if name == "http" else "vless", address=f"{HOST}:{PROXY}")
		if name == "vless":
			config["serverName"] = NAME
		if mode in ("reality", "reality-vision"):
			config["reality"] = dict(shortId=self.sid, publicKey=self.public)
		else:
			config["caFile"] = self.ca
		return dict(socks=dict(listen=f"{HOST}:{SOCKS}"), upstreams=[config])

	def xray(self, mode, server):
		user = dict(id=self.uuid)
		if mode in ("vision", "reality-vision"):
			user["flow"] = "xtls-rprx-vision"
		if mode in ("reality", "reality-vision"):
			settings = dict(serverNames=[NAME], target=f"{HOST}:{TARGET}", privateKey=self.key,
				shortIds=[self.sid]) if server else dict(serverName=NAME, publicKey=self.public,
				shortId=self.sid, fingerprint="chrome")
			stream = dict(network="tcp", security="reality", realitySettings=settings)
		else:
			tls = dict(certificates=[dict(certificateFile=self.cert, keyFile=self.cert_key)]) if server else dict(
				serverName=NAME, certificates=[dict(certificateFile=self.ca, usage="verify")])
			stream = dict(network="tcp", security="tls", tlsSettings=tls)
		if server:
			inbound = dict(listen=HOST, port=PROXY, protocol="vless", streamSettings=stream,
				settings=dict(clients=[user], decryption="none"))
			outbound = dict(protocol="freedom", settings=dict(firewall=[
				dict(action="allow", ip=[f"{HOST}/32"], network="tcp", port=ORIGIN)]))
		else:
			inbound = dict(listen=HOST, port=SOCKS, protocol="socks", settings=dict(auth="noauth", udp=False))
			outbound = dict(protocol="vless", streamSettings=stream,
				settings=dict(address=HOST, port=PROXY, encryption="none", **user))
		return dict(inbounds=[inbound], outbounds=[outbound])

	def sing_box(self, mode, server):
		user = dict(uuid=self.uuid)
		if mode in ("vision", "reality-vision"):
			user["flow"] = "xtls-rprx-vision"
		tls = dict(enabled=True, server_name=NAME)
		if mode in ("reality", "reality-vision"):
			if server:
				tls["reality"] = dict(enabled=True, handshake=dict(server=HOST, server_port=TARGET),
					private_key=self.key, short_id=[self.sid])
			else:
				tls["utls"] = dict(enabled=True, fingerprint="chrome")
				tls["reality"] = dict(enabled=True, public_key=self.public, short_id=self.sid)
		else:
			tls["certificate_path"] = self.cert if server else self.ca
			if server:
				tls["key_path"] = self.cert_key
		if server:
			inbound = dict(type="vless", listen=HOST, listen_port=PROXY, tls=tls, users=[user])
			outbound = dict(type="direct")
		else:
			inbound = dict(type="socks", listen=HOST, listen_port=SOCKS)
			outbound = dict(type="vless", server=HOST, server_port=PROXY, tls=tls, **user)
		return dict(inbounds=[inbound], outbounds=[outbound])

	@asynccontextmanager
	async def engine(self, name, mode, server, theme=None):
		config = self.retriever(mode, server, theme) if name == "retriever" else getattr(self, name)(mode, server)
		role = "server" if server else "client"
		file = self.root / f"{role}.json"
		file.write_text(json.dumps(config))
		port = PROXY if server else SOCKS
		p = subprocess.Popen([self.paths[name], "run", "-c", file], cwd=self.root, env=self.env,
			stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
		try:
			deadline = time.monotonic() + 10
			while True:
				check(p.poll() is None, f"{name} {mode} {role} завершился при запуске")
				with socket.socket() as sock:
					sock.settimeout(.5)
					if not sock.connect_ex((HOST, port)):
						break
				check(time.monotonic() < deadline, f"{name} {role} не открыл порт {port}")
				await asyncio.sleep(.02)
			yield p
			check(p.poll() is None, f"{name} {role} аварийно завершился")
		finally:
			p.terminate()
			try:
				await asyncio.to_thread(p.wait, timeout=3)
			except subprocess.TimeoutExpired:
				p.kill()
				p.wait()


def peak_kib(process):
	lines = Path(f"/proc/{process.pid}/status").read_text().splitlines()
	return int(next(line for line in lines if line.startswith("VmHWM:")).split()[1])


async def request(reader, writer, method, path, host, body=b""):
	writer.write((f"{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n"
		f"Content-Length: {len(body)}\r\n\r\n").encode())
	writer.write(body)
	await writer.drain()
	headers = (await reader.readuntil(b"\r\n\r\n")).split(b"\r\n")
	check(headers[0].split()[1] == b"200", f"{method} {path} — HTTP {headers[0]!r}")
	fields = {k.lower(): v.strip() for k, v in (line.split(b":", 1) for line in headers[1:] if line)}
	size = int(fields[b"content-length"])
	response = await reader.readexactly(size) if method != "HEAD" else await reader.read(1)
	return fields.get(b"content-type"), size, response


async def origin(reader, writer):
	with closing(writer):
		headers = await reader.readuntil(b"\r\n\r\n")
		if not headers.startswith(b"POST /echo ") or await reader.readexactly(len(BLOCK)) != BLOCK:
			return
		writer.write(f"HTTP/1.1 200 OK\r\nContent-Length: {len(BLOCK)}\r\nConnection: close\r\n\r\n".encode())
		writer.write(BLOCK)
		await writer.drain()


async def target(reader, writer):
	with closing(writer):
		if await reader.read(2048):
			writer.write(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
			await writer.drain()


async def transfer(ctx):
	async with asyncio.timeout(15):
		reader, writer = await asyncio.open_connection(HOST, SOCKS)
		with closing(writer):
			writer.write(b"\x05\x01\x00")
			check(await reader.readexactly(2) == b"\x05\x00", "Ошибка приветствия SOCKS5")
			writer.write(b"\x05\x01\x00\x01" + socket.inet_aton(HOST) + ORIGIN.to_bytes(2, "big"))
			result = await reader.readexactly(4)
			check(result[:3] == b"\x05\x00\x00", f"Ошибка подключения SOCKS5 {result!r}")
			size = (await reader.readexactly(1))[0] if result[-1] == 3 else {1: 4, 4: 16}[result[-1]]
			await reader.readexactly(size + 2)
			await writer.start_tls(ctx, server_hostname="origin.test")
			check(writer.get_extra_info("ssl_object").version() == "TLSv1.3", "Ожидается TLS 1.3")
			_, _, data = await request(reader, writer, "POST", "/echo", "origin.test", BLOCK)
			check(data == BLOCK, "Ответ отличается от отправленных данных")
			return 2 * len(BLOCK)


async def site(ctx, path, method="GET"):
	async with asyncio.timeout(15):
		reader, writer = await asyncio.open_connection(HOST, PROXY, ssl=ctx, server_hostname=NAME)
		with closing(writer):
			return await request(reader, writer, method, path, NAME)


async def fallback(ctx, seen):
	seen.clear()
	check((await site(ctx, "/"))[2] == b"ok" and seen == [NAME], "Неверный ответ целевого сайта REALITY")
	# Не принять ошибку проверки сертификата за блокировку чужого имени на стороне прокси.
	try:
		async with asyncio.timeout(5):
			_, writer = await asyncio.open_connection(HOST, PROXY, ssl=ctx, server_hostname="other.test")
	except ssl.SSLCertVerificationError:
		raise
	except (ConnectionResetError, ssl.SSLError):
		pass
	else:
		writer.close()
		raise RuntimeError("REALITY принял другой SNI")
	check(seen == [NAME], "REALITY передал другой SNI на целевой сервер")


class Links(HTMLParser):
	def __init__(self):
		super().__init__()
		self.urls = set()

	def handle_starttag(self, tag, attrs):
		for name, value in attrs:
			if name in ("src", "href") and value and not value.startswith(("mailto:", "tel:", "#")):
				self.urls.add(value)


async def crawl(ctx):
	pending = {"/"}
	found = {}
	while pending:
		path = pending.pop()
		mime, size, data = await site(ctx, path)
		check(size and mime and len(data) == size, f"Пустой ответ {path}")
		check(await site(ctx, path, "HEAD") == (mime, size, b""), f"HEAD отличается на {path}")
		found[path] = data
		if mime.startswith(b"text/html"):
			links = Links()
			links.feed(data.decode())
			for url in links.urls:
				resolved = urlsplit(urljoin(path, url))
				check(not resolved.scheme and not resolved.netloc, f"Внешняя ссылка {url}")
				if resolved.path not in found:
					pending.add(resolved.path)
	for lang in ("en", "ru", "zh-CN"):
		pages = [data for path, data in found.items() if path.startswith(f"/{lang}/")]
		check(len(set(pages)) >= 10, f"Недостаточно разных страниц {lang}")
		check(all(f'<html lang="{lang}">'.encode() in page for page in pages), f"Ошибочный язык {lang}")
	check(found["/"] == found["/en/"], "Неверная домашняя страница")
	check(all(path in found for path in ("/site.css", "/tool.js", "/favicon.svg")), "Не все ресурсы подключены")
	check(found["/cover.webp"].startswith(b"RIFF") and b"WEBP" in found["/cover.webp"][:16], "Нет обложки")
	return found


async def measure(call, full):
	clients, repeats = (16, 32) if full else (2, 2)

	async def run(client):
		results = []
		for i in range(repeats):
			start = time.monotonic()
			volume = await call(client + clients * i)
			results.append((time.monotonic() - start, volume))
		return results

	start = time.monotonic()
	groups = await asyncio.gather(*(run(client) for client in range(clients)))
	elapsed = time.monotonic() - start
	results = [item for group in groups for item in group]
	latencies = sorted(1000 * duration for duration, _ in results)
	size = sum(count for _, count in results)
	return dict(clients=clients, requests=len(results), bytes=size, seconds=elapsed,
		rps=len(results) / elapsed, mib_s=size / MIB / elapsed, median_ms=statistics.median(latencies),
		p95_ms=latencies[math.ceil(.95 * len(results)) - 1])


async def websites(fixture, ctx, origin_ctx, full):
	photos = set()
	for theme in THEMES:
		async with fixture.engine("retriever", "sites", True, theme) as process:
			print(f"GET + HEAD · {theme}", file=sys.stderr)
			files = await crawl(ctx)
			digest = hashlib.sha256(files["/cover.webp"]).digest()
			check(digest not in photos, "Совпадают фотографии разных тем")
			photos.add(digest)
			async with fixture.engine("retriever", "https", False):
				await transfer(origin_ctx)
			paths = sorted(files)

			async def read(i):
				path = paths[i % len(paths)]
				_, _, data = await site(ctx, path)
				check(data == files[path], f"Данные изменились на {path}")
				return len(data)

			stats = await measure(read, full)
			yield dict(mode="sites", theme=theme, resources=len(files), peak_kib=peak_kib(process), **stats)


async def run(fixture, modes, full):
	proxy, site_ctx = certificate(fixture.root, NAME)
	server, client = certificate(fixture.root, "origin.test")
	proxy.set_alpn_protocols(["http/1.1"])
	seen = []
	proxy.sni_callback = lambda _sock, sni, _ctx: seen.append(sni)
	results = []
	async with await asyncio.start_server(origin, HOST, ORIGIN, ssl=server), \
			await asyncio.start_server(target, HOST, TARGET, ssl=proxy):
		for mode in modes:
			if mode == "sites":
				async for result in websites(fixture, site_ctx, client, full):
					results.append(result)
				continue
			pairs = [("retriever", "retriever")]
			if mode != "https":
				for other in sorted(fixture.paths.keys() - {"retriever"}):
					pairs.extend([("retriever", other), (other, "retriever")])
			for src, dest in pairs:
				print(f"{mode} · {src} → {dest}", file=sys.stderr)
				async with fixture.engine(dest, mode, True) as s, fixture.engine(src, mode, False) as c:
					size = await transfer(client)
					stats = dict(requests=1, bytes=size)
					if src == dest:
						if mode in ("reality", "reality-vision"):
							await fallback(site_ctx, seen)
						stats = await measure(lambda _: transfer(client), full)
					results.append(dict(mode=mode, client=src, server=dest, client_peak_kib=peak_kib(c),
						server_peak_kib=peak_kib(s), **stats))
	return results


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	parser.add_argument("--xray", type=Path, help="бинарный файл Xray-core для проверки обеих ролей")
	parser.add_argument("--sing-box", type=Path, help="бинарный файл sing-box для проверки обеих ролей")
	parser.add_argument("--mode", choices=MODES, action="append", help="можно указать несколько раз")
	parser.add_argument("--profile", choices=["smoke", "full"], default="smoke")
	parser.add_argument("--json", type=Path, help="записать результат в файл")
	args = parser.parse_args()
	paths = {"retriever": args.binary}
	if args.xray:
		paths["xray"] = args.xray
	if args.sing_box:
		paths["sing_box"] = args.sing_box
	for name, path in paths.items():
		if not path.is_file() or not os.access(path, os.X_OK):
			parser.error(f"Нет исполняемого файла {path}")
		paths[name] = path.resolve()
	isolate()
	signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
	with tempfile.TemporaryDirectory(prefix="retriever-transport-") as directory:
		fixture = Fixture(Path(directory), paths)
		versions = {name: subprocess.check_output([exe, "version"], cwd=directory, env=fixture.env,
			text=True, timeout=10).splitlines()[0] for name, exe in paths.items()}
		results = asyncio.run(run(fixture, args.mode or MODES, args.profile == "full"))
	report = json.dumps(dict(versions=versions, profile=args.profile, results=results), indent=2)
	if args.json:
		args.json.write_text(report + "\n")
	else:
		print(report)


if __name__ == "__main__":
	main()
