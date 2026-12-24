#!/usr/bin/env python3
"""Изолированная проверка четырёх DNS-протоколов. См. tests/load.md."""

import argparse
import asyncio
import gzip
import ipaddress
import json
import os
import random
import socket
import ssl
import statistics
import struct
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

if __name__ == "__main__":
	sys.dont_write_bytecode = True

from load import HOST, isolate, retriever

RULES = 10000
ANSWER = socket.inet_aton("192.0.2.17")
ANSWER6 = socket.inet_pton(socket.AF_INET6, "2001:db8:ffff::17")

# Код страны IPv4, код страны IPv6, ответ через прокси, исключение CIDR.
CASES = (
	("DE", "DE", False, False),
	("US", "US", True, False),
	("DE", "US", True, False),
	("US", "DE", True, False),
	("DE", "DE", True, True),
	("US", "US", False, True),
)


def isolate_geo():
	# bind выполняется только после успешного unshare с приватным распространением монтирований.
	resolver = f"nameserver {HOST}\n"
	if os.environ.pop("RETRIEVER_DNS_TEST_NS", None):
		if {n for _, n in socket.if_nameindex()} != {"lo"} or Path("/etc/resolv.conf").read_text() != resolver:
			raise RuntimeError("GeoIP benchmark requires an isolated loopback resolver")
		return
	with tempfile.TemporaryDirectory(prefix="retriever-dns-ns-") as directory:
		path = Path(directory) / "resolv.conf"
		path.write_text(resolver)
		result = subprocess.run([
			"unshare", "--net", "--mount", "--map-root-user", "--propagation", "private",
			"sh", "-ec", 'ip link set lo up; mount --bind "$1" /etc/resolv.conf; shift; exec "$@"',
			"geo", path, sys.executable, "-B", *sys.argv,
		], env=dict(os.environ, RETRIEVER_DNS_TEST_NS="1"))
		raise SystemExit(result.returncode)


def generated_table(path):
	# Диапазоны из частного IPv4 и документационного IPv6 остаются локальными данными.
	with path.open("w") as out:
		for family, base in ((socket.AF_INET, "10.0.0.0"), (socket.AF_INET6, "2001:db8::")):
			first = socket.inet_pton(family, base)
			start = int.from_bytes(first, "big")
			for i in range(350000):
				ip = socket.inet_ntop(family, (start + i).to_bytes(len(first), "big"))
				out.write(f"{ip},{ip},{'DE' if i % 2 == 0 else 'US'}\n")


def geo_table(root, source):
	path = root / "country.csv"
	if source:
		if not source.is_file():
			raise ValueError("--geo-file requires a regular file")
		path.symlink_to(source.resolve(strict=True))
	else:
		generated_table(path)
	with path.open("rb") as f:
		read = gzip.open if f.read(2) == b"\x1f\x8b" else open
	rows = 0
	# Равномерная воспроизводимая выборка из всей базы, без её копии в памяти.
	sample = {(country, kind): [] for country in ("DE", "US") for kind in (1, 28)}
	counts = dict.fromkeys(sample, 0)
	rng = random.Random(1)
	with read(path, "rt", encoding="utf-8") as file:
		for line in file:
			if not line.strip() or line.lstrip().startswith("#"):
				continue
			start, _, code = map(str.strip, line.split(","))
			rows += 1
			key = (code, 28 if ":" in start else 1)
			if key not in sample:
				continue
			counts[key] += 1
			pool = sample[key]
			if len(pool) < 2048:
				pool.append(start)
			else:
				slot = rng.randrange(counts[key])
				if slot < len(pool):
					pool[slot] = start
	for key, pool in sample.items():
		if len(pool) < 2:
			raise ValueError("GeoIP test requires at least two ranges each for DE and US in IPv4 and IPv6")
		rng.shuffle(pool)
		sample[key] = [ipaddress.ip_address(ip).packed for ip in pool]
	return sample, rows


def configure(root, ports, geo):
	plain, dot, sni = ports
	config = f"""smartDns:
  domain: dns.example.org
  publicIp: 192.0.2.17
  tls: {{mode: manual, cert: cert.pem, key: key.pem}}
  plain: {{listen: '{HOST}:{plain}'}}
  dot: {{listen: '{HOST}:{dot}'}}
  sni: {{listen: '{HOST}:{sni}'}}
"""
	if geo:
		# Нулевой элемент каждой выборки зарезервирован только для правил CIDR.
		def cidrs(code):
			return [f"{ipaddress.ip_address(geo[code, kind][0])}/{bits}" for kind, bits in [(1, 32), (28, 128)]]
		config += f"""  publicIpv6: '2001:db8:ffff::17'
  rules:
    geoIp: {{file: country.csv}}
    direct:
      countries: [DE]
      cidrs: {json.dumps(cidrs("US"))}
    proxy:
      countries: [US]
      cidrs: {json.dumps(cidrs("DE"))}
dns: {{mode: system}}
"""
	else:
		config += """  rules:
    proxy:
      files: [domains.txt]
"""
		(root / "domains.txt").write_text("".join(f"d{i}.example.org\n" for i in range(RULES)))
	(root / "config.yml").write_text(config + "upstreams: [{type: direct}]\n")
	subprocess.run(["openssl", "req", "-x509", "-nodes", "-days", "1",
		"-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
		"-subj", "/CN=dns.example.org", "-addext", "subjectAltName=DNS:dns.example.org",
		"-keyout", "key.pem", "-out", "cert.pem"], cwd=root, check=True, stderr=subprocess.PIPE)
	return ssl.create_default_context(cafile=str(root / "cert.pem"))


def question(i, kind):
	label = f"d{i % RULES}".encode()
	return (struct.pack("!6HB", i % 65536, 256, 1, 0, 0, 0, len(label))
		+ label + b"\x07example\x03org\0" + struct.pack("!HH", kind, 1))


def address(geo, index, kind):
	v4, v6, _, cidr = CASES[(index // 2) % len(CASES)]
	pool = geo[v4 if kind == 1 else v6, kind]
	return pool[0 if cidr else 1 + (index // (2 * len(CASES))) % (len(pool) - 1)]


class Resolver(asyncio.DatagramProtocol):
	def __init__(self, geo):
		self.geo = geo
		self.count = {1: 0, 28: 0}

	def connection_made(self, transport):
		self.transport = transport

	def datagram_received(self, data, peer):
		# На каждый клиентский запрос Retriever параллельно запрашивает обе семьи.
		index = int(data[14:13 + data[12]])
		kind = int.from_bytes(data[-4:-2], "big")
		target = address(self.geo, index, kind)
		reply = (data[:2] + struct.pack("!5H", 0x8180, 1, 1, 0, 0) + data[12:]
			+ struct.pack("!HHHIH", 0xc00c, kind, 1, 60, len(target)) + target)
		self.count[kind] += 1
		self.transport.sendto(reply, peer)


async def bench(kind, port, context, clients, count, geo):
	loop = asyncio.get_running_loop()
	options = {"ssl": context, "server_hostname": "dns.example.org"} if kind in ("dot", "doh") else {}
	ready = asyncio.Queue()
	start = asyncio.Event()
	samples = []

	async def client(index):
		if kind == "udp":
			sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
			sock.setblocking(False)
			sock.connect((HOST, port))
		else:
			reader, writer = await asyncio.open_connection(HOST, port, **options)
		try:
			for seq in range(-1, count):
				if seq == 0:
					ready.put_nowait(None)
					await start.wait()
				number = index * count + seq
				label = number % RULES
				record = 28 if geo and label % 2 else 1
				q = question(number, record)
				expected = ANSWER6 if record == 28 else ANSWER
				if geo and not CASES[(label // 2) % len(CASES)][2]:
					expected = address(geo, label, record)
				begin = time.monotonic()
				if kind == "udp":
					await loop.sock_sendall(sock, q)
					reply = await loop.sock_recv(sock, 4096)
				elif kind == "doh":
					writer.write(b"POST /dns-query HTTP/1.1\r\nHost: dns.example.org\r\n"
						b"Content-Type: application/dns-message\r\nContent-Length: "
						+ str(len(q)).encode() + b"\r\n\r\n" + q)
					await writer.drain()
					head = (await reader.readuntil(b"\r\n\r\n")).lower().splitlines()
					if not head[0].startswith(b"http/1.1 200 "):
						raise ValueError("Unexpected HTTP status")
					length = next(int(h.partition(b":")[2]) for h in head if h.startswith(b"content-length:"))
					reply = await reader.readexactly(length)
				else:
					writer.write(struct.pack("!H", len(q)) + q)
					await writer.drain()
					size = struct.unpack("!H", await reader.readexactly(2))[0]
					reply = await reader.readexactly(size)
				if (len(reply) < len(q) + 10 + len(expected) or reply[:2] != q[:2] or not reply[2] & 128
						or reply[3] & 15 or reply[6:8] != b"\0\1" or reply[12:len(q)] != q[12:]
						or not reply.endswith(struct.pack("!H", len(expected)) + expected)):
					raise ValueError(f"{kind}: invalid DNS answer")
				if seq >= 0:
					samples.append((time.monotonic() - begin) * 1000)
		finally:
			if kind == "udp":
				sock.close()
			else:
				writer.close()

	async def measure():
		for _ in range(clients):
			await ready.get()
		begin = time.monotonic()
		start.set()
		return begin

	if geo:
		transport, resolver = await loop.create_datagram_endpoint(lambda: Resolver(geo), local_addr=(HOST, 53))
	try:
		result = await asyncio.wait_for(asyncio.gather(measure(), *(client(i) for i in range(clients))), 90)
		elapsed = time.monotonic() - result[0]
	finally:
		if geo:
			transport.close()

	stats = {"requests": len(samples), "seconds": elapsed, "qps": len(samples) / elapsed,
		"p50_ms": statistics.median(samples), "p95_ms": statistics.quantiles(samples, n=20)[18]}
	if geo:
		expected_count = clients * (count + 1)
		if resolver.count != {1: expected_count, 28: expected_count}:
			raise ValueError(f"{kind}: expected {expected_count} upstream queries per family, got {resolver.count}")
		stats["upstream_with_warmup"] = {"A": resolver.count[1], "AAAA": resolver.count[28]}
	return stats


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	parser.add_argument("--profile", choices=["domains", "geoip"], default="domains")
	parser.add_argument("--geo-file", type=Path, help="Local DB-IP compatible CSV or CSV.gz for --profile geoip")
	parser.add_argument("--clients", type=int, default=16)
	parser.add_argument("--per-client", type=int, default=1000)
	args = parser.parse_args()
	if args.clients < 1 or args.per_client < 1 or args.clients * args.per_client < 20:
		parser.error("Expected positive counts and at least 20 queries")
	if args.profile == "geoip":
		isolate_geo()
	else:
		if args.geo_file:
			parser.error("--geo-file requires --profile geoip")
		isolate()
	binary = args.binary.resolve(strict=True)
	with tempfile.TemporaryDirectory(prefix="retriever-dns-load-") as directory:
		root = Path(directory)
		results = {"version": subprocess.check_output([binary, "version"], cwd=root, text=True).strip(),
			"clients": args.clients, "domain_rules": RULES, "cpus": 1}
		with ExitStack() as stack:
			reserved = [stack.enter_context(socket.socket()) for _ in range(3)]
			for sock in reserved:
				sock.bind((HOST, 0))
			ports = [sock.getsockname()[1] for sock in reserved]
		geo = None
		if args.profile == "geoip":
			geo, rows = geo_table(root, args.geo_file)
			results.update(profile="geoip", domain_rules=0, geo_rows=rows,
				geo_source="file" if args.geo_file else "synthetic", cidr_rules=4)
		tls = configure(root, ports, geo)
		with retriever(binary, root, ports) as proc:
			for kind, port in zip(("udp", "tcp", "dot", "doh"), [ports[0], *ports]):
				print(kind, file=sys.stderr)
				results[kind] = asyncio.run(bench(kind, port, tls, args.clients, args.per_client, geo))
			results["peak_rss_kib"] = int(next(line.split()[1] for line in
				(proc / "status").read_text().splitlines() if line.startswith("VmHWM:")))
	print(json.dumps(results, indent=2))


if __name__ == "__main__":
	main()
