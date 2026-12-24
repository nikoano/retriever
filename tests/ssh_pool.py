#!/usr/bin/env python3
"""Первый канал, повторный всплеск и простой SSH-пула на loopback. Нужен Linux."""

import argparse
import asyncio
import json
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

sys.dont_write_bytecode = True
from load import HOST, configure, isolate, retriever, ssh_count


async def wave(proxy, mirror, auth, count, proc, ssh):
	target = f"{HOST}:{mirror}"
	connect = f"CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n".encode()
	request = (f"GET /v2/ HTTP/1.1\r\nHost: {target}\r\nAuthorization: {auth}\r\n"
		"Connection: close\r\n\r\n").encode()
	writers = []

	async def open_channel():
		started = time.monotonic()
		reader, writer = await asyncio.open_connection(HOST, proxy)
		writers.append(writer)
		writer.write(connect)
		reply = await reader.readuntil(b"\r\n\r\n")
		if not reply.startswith(b"HTTP/1.1 200 "):
			raise ValueError("CONNECT failed")
		return reader, (time.monotonic() - started) * 1000

	try:
		# Удерживаем все каналы, пока последний не откроется.
		opened = await asyncio.gather(*(open_channel() for _ in range(count)))
		connections = ssh_count(proc, ssh)
		for writer in writers:
			writer.write(request)
		replies = await asyncio.gather(*(reader.read() for reader, _ in opened))
		if any(not r.startswith(b"HTTP/1.1 200 ") or not r.endswith(b"\r\n\r\n{}") for r in replies):
			raise ValueError("Invalid response through SSH")
	finally:
		for writer in writers:
			writer.close()
		await asyncio.gather(*(writer.wait_closed() for writer in writers))
	times = [ms for _, ms in opened]
	return {"median_ms": statistics.median(times), "last_ms": max(times), "sessions": connections}


def run(binary, root, target, pause, idle):
	with ExitStack() as ports:
		sockets = [ports.enter_context(socket.socket()) for _ in range(3)]
		for sock in sockets:
			sock.bind((HOST, 0))
		ssh, proxy, mirror = [sock.getsockname()[1] for sock in sockets]
		auth = configure(root, ssh, proxy, mirror)
		path = root / "config.yml"
		lines = [line for line in path.read_text().splitlines() if not line.startswith("    pool:")]
		options = []
		if target:
			options.append(f"targetChannelsPerConnection: {target}")
		if idle:
			options.append(f"idleTimeout: {idle}s")
		if options:
			lines.append("    pool: {" + ", ".join(options) + "}")
		path.write_text("\n".join(lines) + "\n")

	with retriever(binary, root, (ssh, proxy, mirror)) as proc:
		def burst(n):
			return asyncio.run(asyncio.wait_for(wave(proxy, mirror, auth, n, proc, ssh), 20))

		result = {"target": target or "default", "pause_s": pause, "idle_s": idle or "default"}
		if ssh_count(proc, ssh):
			raise ValueError("SSH pool opened without demand")
		result["first"] = burst(1)
		result["burst"] = burst(32)
		time.sleep(pause)
		result["before_repeat"] = ssh_count(proc, ssh)
		result["repeat"] = burst(32)
		stats = {k.rstrip(":"): int(v) for line in (proc / "status").read_text().splitlines()
			if line.startswith(("VmHWM:", "VmRSS:")) for k, v, _ in [line.split()]}
		result["peak_rss_kib"] = stats["VmHWM"]
		if idle:
			time.sleep(idle + 2)
			result["after_idle"] = ssh_count(proc, ssh)
			if result["after_idle"]:
				raise ValueError("Idle pool did not shrink")
		return result


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	parser.add_argument("--target", type=int, choices=[4, 8, 16], help="targetChannelsPerConnection")
	parser.add_argument("--pause", type=int, default=1, choices=range(61), metavar="0..60")
	parser.add_argument("--idle", type=int, choices=range(1, 301), metavar="1..300", help="idleTimeout в секундах")
	args = parser.parse_args()
	binary = args.binary.resolve(strict=True)
	isolate()
	with tempfile.TemporaryDirectory(prefix="retriever-pool-") as directory:
		result = run(binary, Path(directory), args.target, args.pause, args.idle)
		result["version"] = subprocess.check_output([binary, "--version"], cwd=directory, env={}, text=True, timeout=10).strip()
	print(json.dumps(result, indent=2))


if __name__ == "__main__":
	main()
