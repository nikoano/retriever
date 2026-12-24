#!/usr/bin/env python3
"""Покрытие Rust-кода на Linux. Требуется rustup component add llvm-tools-preview."""

import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path


def test_binaries(work):
	# Инструментируем только сам проект. Счётчики дочернего CLI должны пережить kill_on_drop.
	wrapper = work / "rustc"
	wrapper.write_text("""#!/bin/sh
exec "$@" -C instrument-coverage -C llvm-args=-runtime-counter-relocation -C llvm-args=-instrprof-atomic-counter-update-all
""")
	wrapper.chmod(0o700)
	raw = work / "raw"
	raw.mkdir()
	env = dict(os.environ, RUSTC_WORKSPACE_WRAPPER=str(wrapper), LLVM_PROFILE_FILE=str(raw / "%p-%m%c.profraw"))
	cargo = ["cargo", "test", "--locked", "-p", "retriever"]
	build = subprocess.check_output([*cargo, "--no-run", "--message-format=json-render-diagnostics"], env=env)
	objects = {}
	for line in build.splitlines():
		item = json.loads(line)
		if item["reason"] == "compiler-artifact" and item["executable"]:
			objects[item["target"]["name"], item["profile"]["test"]] = item["executable"]
	# У тестов CLI своя карта покрытия, которой нет в обычном бинарнике.
	cli = objects["retriever", False]
	cli_tests = objects["retriever", True]
	core_tests = objects["retriever_core", True]
	subprocess.run([*cargo, "--", "--test-threads=1"], env=env, check=True)
	return cli, cli_tests, core_tests


def test_lines(path):
	# После rustfmt закрывающая скобка модуля или функции выровнена по атрибуту.
	end = None
	for number, line in enumerate(path.read_text().splitlines(), 1):
		if line.strip() == "#[cfg(test)]":
			end = line[:line.index("#")] + "}"
		elif end is not None:
			yield number
			indent = end[:-1]
			if line == end or (line.rstrip().endswith(";") and line.removeprefix(indent) == line.lstrip()):
				end = None
	if end is not None:
		raise ValueError(f"{path}: не найдена граница #[cfg(test)]")


def production(lcov):
	files = {}
	source = Path.cwd() / "src"
	for section in lcov.split("end_of_record"):
		for line in section.strip().splitlines():
			if line.startswith("SF:"):
				path = Path(line[3:]).resolve()
				if not path.is_relative_to(source) or "tests" in path.relative_to(source).parts or path.name in ("tests.rs", "acme_test.rs", "test_server.rs"):
					break
				counts = files.setdefault(path.relative_to(Path.cwd()), {})
				exclude = set(test_lines(path))
			elif line.startswith("DA:"):
				number, count = map(int, line[3:].split(",")[:2])
				if number not in exclude:
					counts[number] = counts.get(number, 0) + count
	if not files.get(Path("src/main.rs")):
		raise RuntimeError("В отчёте нет строк src/main.rs")
	return files


def report(files, path):
	hit = total = 0
	path.parent.mkdir(parents=True, exist_ok=True)
	with path.open("w") as out:
		for name, counts in sorted(files.items()):
			print(f"SF:{name}", file=out)
			for number, count in sorted(counts.items()):
				print(f"DA:{number},{count}", file=out)
			covered = sum(count > 0 for count in counts.values())
			print(f"LF:{len(counts)}\nLH:{covered}\nend_of_record", file=out)
			hit += covered
			total += len(counts)
			print(f"{name}: {covered}/{len(counts)}")
	value = 100 * hit / total
	summary = f"Покрытие строк Rust · {value:.2f}% ({hit}/{total})"
	print(summary)
	if filename := os.getenv("GITHUB_STEP_SUMMARY"):
		with open(filename, "a") as out:
			print(summary, file=out)
	return value


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--minimum", type=float, default=0)
	parser.add_argument("--output", type=Path, default=Path("target/lcov.info"))
	args = parser.parse_args()
	lib = subprocess.check_output(["rustc", "--print", "target-libdir"], text=True).strip()
	tools = Path(os.environ.get("LLVM_TOOLS", Path(lib).parent / "bin"))
	if not (tools / "llvm-cov").is_file():
		parser.error("Нужен компонент llvm-tools-preview для закреплённой версии Rust")
	with tempfile.TemporaryDirectory() as temp:
		work = Path(temp)
		cli, cli_tests, core_tests = test_binaries(work)
		merged = work / "tests.profdata"
		subprocess.run([tools / "llvm-profdata", "merge", "-sparse", work / "raw", "-o", merged], check=True)
		data = subprocess.check_output([tools / "llvm-cov", "export", "--format=lcov", cli,
			"--object", cli_tests, "--object", core_tests, f"--instr-profile={merged}"], text=True)
		if report(production(data), args.output) < args.minimum:
			raise SystemExit(f"Покрытие ниже порога {args.minimum}%")


if __name__ == "__main__":
	main()
