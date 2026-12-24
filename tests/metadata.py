#!/usr/bin/env python3
"""Замер RSS при обработке индексов Argo Helm, npm и PyPI. Нужен доступ к публичным репозиториям."""

import argparse
import base64
import hashlib
import http.client
import json
import os
import platform
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
from pathlib import Path

HOST = "127.0.0.1"
CASES = {
	"helm": ("/helm/argo/index.yaml", "https://argoproj.github.io/argo-helm/index.yaml", "*/*"),
	"npm": ("/npm/typescript", "https://registry.npmjs.org/typescript", "application/json"),
	"pypi": ("/pypi/simple/numpy/", "https://pypi.org/simple/numpy/", "application/vnd.pypi.simple.v1+json"),
}


def usage(proc):
	stats = {}
	for line in (proc / "status").read_text().splitlines():
		if line.startswith(("VmRSS:", "VmHWM:")):
			key, value, unit = line.split()
			if unit != "kB":
				raise ValueError(f"Unexpected memory unit: {line}")
			stats[key[:-1]] = int(value)
	return stats["VmRSS"], stats["VmHWM"]


def get(port, auth, path, accept, barrier=None):
	with closing(http.client.HTTPConnection(HOST, port, timeout=100)) as conn:
		conn.connect()
		if barrier is not None:
			barrier.wait(timeout=5)
		start = time.monotonic()
		conn.request("GET", path, headers={"Accept": accept, "Authorization": auth, "Connection": "close"})
		with conn.getresponse() as response:
			headers = time.monotonic()
			if response.status != 200:
				raise ValueError(f"{path}: HTTP {response.status}")
			body = response.read()
			return start, headers, time.monotonic(), response.getheader("Content-Type"), body


def validate(case, body, base):
	if case == "helm":
		charts = body.count(b"\n      name: argo-cd\n")
		urls = body.count(base.encode() + b"/helm/argo/")
		if not charts or urls < charts:
			raise ValueError("Missing argo-cd entries or rewritten chart URLs")
		return {"argo_cd_versions": charts, "local_chart_urls": urls}
	doc = json.loads(body)
	if case == "npm":
		versions = doc["versions"]
		if doc["name"] != "typescript" or len(versions) <= 500:
			raise ValueError("Expected the full TypeScript version index")
		links = [v["dist"]["tarball"] for v in versions.values()]
		if not all(url.startswith(base + "/npm/") for url in links):
			raise ValueError("Unrewritten npm tarball URL")
		return {"versions": len(versions), "local_tarballs": len(links)}
	if doc["name"].lower() != "numpy" or not doc["files"]:
		raise ValueError("Expected the NumPy file index")
	if not all(f["url"].startswith(base + "/pypi/packages/") for f in doc["files"]):
		raise ValueError("Unrewritten PyPI file URL")
	return {"files": len(doc["files"])}


@contextmanager
def retriever(binary, root, port, base):
	password = secrets.token_hex(18)
	auth = "Basic " + base64.b64encode(f"reader:{password}".encode()).decode()
	(root / "config.yml").write_text(f"""mirror:
  listen: {HOST}:{port}
  publicUrl: {base}
  auth: {{password: '{password}'}}
  sources:
    helm:
      argo: https://argoproj.github.io/argo-helm/
upstreams: [{{type: direct}}]
""")
	process = subprocess.Popen([binary, "run", "-c", "config.yml"], cwd=root,
		env={}, stdout=sys.stderr)
	try:
		deadline = time.monotonic() + 10
		while True:
			if process.poll() is not None:
				raise RuntimeError(f"Retriever exited with status {process.returncode}")
			try:
				if get(port, auth, "/v2/", "*/*")[-1] != b"{}":
					raise ValueError("Invalid /v2/ response")
				break
			except ConnectionRefusedError:
				if time.monotonic() > deadline:
					raise TimeoutError("Mirror failed to start")
				time.sleep(.02)
		yield Path(f"/proc/{process.pid}"), auth
	finally:
		process.terminate()
		try:
			process.wait(timeout=5)
		except subprocess.TimeoutExpired:
			process.kill()
			process.wait()
	if process.returncode:
		raise RuntimeError(f"Retriever exited with status {process.returncode}")


def measure(binary, case, count):
	path, source, accept = CASES[case]
	with socket.socket() as sock:
		sock.bind((HOST, 0))
		port = sock.getsockname()[1]
	base = f"http://{HOST}:{port}"
	with tempfile.TemporaryDirectory(prefix="retriever-metadata-") as directory:
		with retriever(binary, Path(directory), port, base) as (proc, auth):
			time.sleep(.1)
			before, idle_peak = usage(proc)
			barrier = threading.Barrier(count)
			with ThreadPoolExecutor(count) as pool:
				jobs = [pool.submit(get, port, auth, path, accept, barrier) for _ in range(count)]
				results = [job.result() for job in jobs]
			time.sleep(.25)
			after, peak = usage(proc)
	starts, headers, ends, _, _ = zip(*results)
	if max(starts) >= min(headers):
		raise RuntimeError("The requests did not overlap")
	responses = []
	for start, received, done, mime, body in results:
		# Случайный порт зеркала меняется между запусками.
		normalized = body.replace(base.encode(), b"http://127.0.0.1:00000")
		responses.append({
			"bytes": len(body), "normalized_sha256": hashlib.sha256(normalized).hexdigest(),
			"content_type": mime, "headers_ms": round((received - start) * 1000, 2),
			"total_ms": round((done - start) * 1000, 2), **validate(case, body, base),
		})
	return {
		"case": case, "concurrent": count, "source": source, "path": path, "accept": accept,
		"rss_before_kib": before, "hwm_before_kib": idle_peak, "rss_after_250ms_kib": after,
		"hwm_kib": peak, "peak_minus_idle_kib": peak - before,
		"start_gap_ms": round((max(starts) - min(starts)) * 1000, 3),
		"elapsed_ms": round((max(ends) - min(starts)) * 1000, 2), "responses": responses,
	}


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"),
		help="путь к бинарному файлу (по умолчанию target/release/retriever)")
	parser.add_argument("--only", choices=CASES, help="замер для одного источника")
	parser.add_argument("--count", type=int, choices=[1, 2], help="только один или два одновременных запроса")
	args = parser.parse_args()
	binary = args.binary.resolve()
	if not binary.is_file() or not os.access(binary, os.X_OK):
		parser.error(f"Executable not found: {binary}")
	signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
	with tempfile.TemporaryDirectory(prefix="retriever-metadata-") as directory:
		version = subprocess.check_output([binary, "--version"], cwd=directory, env={}, text=True, timeout=10)
	records, failures = [], []
	report = {
		"binary_version": version.strip(), "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
		"kernel": platform.release(), "arch": platform.machine(), "cpus": len(os.sched_getaffinity(0)),
		"started_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
		"measurements": records, "errors": failures,
	}
	for name in ([args.only] if args.only else CASES):
		for count in ([args.count] if args.count else [1, 2]):
			print(f"{name} x{count}", file=sys.stderr)
			try:
				records.append(measure(binary, name, count))
			except Exception as error:
				failures.append({"case": name, "concurrent": count, "error": str(error)})
				print(error, file=sys.stderr)
				break
			time.sleep(.5)
	print(json.dumps(report, indent=2))
	if failures:
		sys.exit(1)


if __name__ == "__main__":
	main()
