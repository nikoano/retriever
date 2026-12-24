#!/usr/bin/env python3
"""Локальная проверка .github/release.sh с заглушками GitHub, Docker и Cosign."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


IMAGE = "ghcr.io/owner/retriever"
INDEX = "sha256:" + "a" * 64
AMD64 = "sha256:" + "b" * 64
SHA = "c" * 40
SIGNED = {"retriever-linux-amd64", "retriever-linux-arm64", "install.sh", "SHA256SUMS"}
ASSETS = SIGNED | {"LICENSE", "image-size.json"} | {name + ".sigstore.json" for name in SIGNED}


def stub(tool, args):
	root = Path(os.environ["HOME"])
	tag = os.environ["GITHUB_REF_NAME"]
	versioned = IMAGE + ":" + tag[1:]

	def option(name):
		return args[args.index(name) + 1]

	def record(event):
		with (root / "events").open("a") as log:
			print(event, file=log)
		if event == os.environ["FAIL"]:
			sys.exit(42)

	if tool == "gh" and args[0] == "api":
		assert "--paginate" in args and "repos/Owner/Retriever/releases?per_page=100" in args
		pages = json.loads(os.environ["PAGES"])
		print(json.dumps(pages[0]))
		record("api")
		for page in pages[1:]:
			print(json.dumps(page))
	elif tool == "gh":
		assert os.environ["GH_REPO"] == "Owner/Retriever"
		assert args[0] == "release" and args[2] == tag
		if args[1] == "upload":
			assert "--clobber" in args
			files = [Path(p) for p in args[3:] if p != "--clobber"]
			assert {p.name for p in files} == ASSETS and all(p.is_file() for p in files)
			record("upload")
		else:
			notes = Path(option("--notes-file")).read_text()
			assert notes.strip() == f"- Изменения {tag}\n\n<!-- retriever {SHA} -->", notes
			(root / "notes").write_text(notes)
			if args[1] == "create":
				assert "--draft" in args and "--verify-tag" in args
				record("draft")
			else:
				assert args[1] == "edit" and "--draft=false" in args
				record(next(a for a in args if a.startswith("--latest=")))
	elif tool == "cosign":
		if args[0] == "sign-blob":
			assert args[-1] in SIGNED and option("--bundle") == args[-1] + ".sigstore.json"
			Path(option("--bundle")).write_text("bundle")
		else:
			assert args[0] in ("sign", "verify") and args[-1] == IMAGE + "@" + INDEX
			if args[0] == "verify":
				identity = "https://github.invalid/Owner/Retriever/.github/workflows/build.yml@refs/tags/" + tag
				assert option("--certificate-identity") == identity
				assert option("--certificate-oidc-issuer") == "https://token.actions.githubusercontent.com"
			record(args[0])
	elif args[0] == "login":
		assert sys.stdin.read().strip() == "test"
		record("login")
	elif args[:2] == ["buildx", "build"]:
		assert option("--tag") == versioned and "--push" in args
		Path(option("--metadata-file")).write_text(json.dumps({"containerimage.digest": INDEX}))
		record("build")
	elif args[:3] == ["buildx", "imagetools", "inspect"]:
		if args[3] == versioned:
			assert "--format" in args
			print(INDEX)
			record("inspect")
		elif args[3] == IMAGE + "@" + INDEX:
			print(json.dumps({"manifests": [
				{"platform": {"os": "linux", "architecture": "arm64"}, "digest": "other"},
				{"platform": {"os": "linux", "architecture": "amd64"}, "digest": AMD64},
			]}))
		else:
			assert args[3] == IMAGE + "@" + AMD64
			print(json.dumps({"config": {"size": 5000000}, "layers": [{"size": 1048576}, {"size": 270000}]}))
	else:
		assert args[:3] == ["buildx", "imagetools", "create"]
		assert option("--tag") == IMAGE + ":latest" and args[-1] == IMAGE + "@" + INDEX
		record("latest")


def release(tag, draft=False, body="", prerelease=False):
	return dict(tag_name=tag, draft=draft, body=body, prerelease=prerelease)


def test(root):
	script = Path(__file__).resolve().parents[1] / ".github" / "release.sh"
	# В PATH нет настоящих клиентов публикации, а в окружении нет токенов раннера.
	bin_dir = root / "bin"
	bin_dir.mkdir()
	for name in ("bash", "awk", "mktemp", "rm", "jq", "sort", "tail", "cp", "sha256sum"):
		(bin_dir / name).symlink_to(shutil.which(name))
	(bin_dir / "python3").symlink_to(sys.executable)
	for name in ("gh", "docker", "cosign"):
		shutil.copyfile(__file__, bin_dir / name)
		(bin_dir / name).chmod(0o700)
	for name in ("install.sh", "LICENSE"):
		(root / name).write_text(name)
	(root / "CHANGELOG.md").write_text(
		"## 1.11.0\n\n- Другая версия\n\n## 1.10.0\n\n- Изменения v1.10.0\n"
		"## 1.9.9\n\n- Изменения v1.9.9\n## 1.9.8\n\n- Ещё одна версия\n## 1.9.7\n\n")
	tag = "v1.10.0"
	first = [release("v1.9.8"), release("v8.0.0", draft=True),
		release("v9.0.0", prerelease=True), release("v7.0.0-rc.1")]

	def run(expected, *existing, fail="", version=tag, rejected=False):
		# Каждый повтор получает чистый dist, как на новом раннере.
		dist = root / "dist"
		if dist.exists():
			shutil.rmtree(dist)
		dist.mkdir()
		for arch in ("amd64", "arm64"):
			(dist / ("retriever-linux-" + arch)).write_text(arch)
		events = root / "events"
		events.write_text("")
		env = dict(PATH=str(bin_dir), HOME=str(root), TMPDIR=str(root), GH_TOKEN="test",
			GITHUB_REPOSITORY="Owner/Retriever", GITHUB_ACTOR="test", GITHUB_SHA=SHA,
			GITHUB_REF_NAME=version, GITHUB_SERVER_URL="https://github.invalid",
			PAGES=json.dumps([first, existing]), FAIL=fail)
		result = subprocess.run(["bash", script], cwd=root, env=env, capture_output=True,
			text=True, timeout=20)
		actual = events.read_text().splitlines()
		assert actual == expected.split(), (version, fail, actual, result.stderr)
		assert bool(result.returncode) == bool(fail or rejected), (version, fail, result.stderr)
		if "upload" in actual:
			assert json.loads((dist / "image-size.json").read_text())["message"] == "1.3 MiB"
			assert "  image-size.json\n" in (dist / "SHA256SUMS").read_text()

	build = "api login build sign"
	retry = "api login inspect verify"
	run("", version="v1.12.0", rejected=True)
	run("", version="v1.9.7", rejected=True)
	run("api", fail="api")
	run("api", release(tag, draft=True, body="<!-- retriever another -->"), rejected=True)
	run(build + " draft upload --latest=true latest")
	run(build + " draft upload", fail="upload")
	notes = (root / "notes").read_text()
	run(build + " upload --latest=true latest", release(tag, True, notes), fail="latest")
	published = release(tag, body=notes)
	run(retry, published, fail="verify")
	run(retry + " latest", published)
	run(build + " draft upload --latest=false", published, version="v1.9.9")
	print("Release checks passed")


if __name__ == "__main__":
	tool = Path(sys.argv[0]).name
	if tool in ("gh", "docker", "cosign"):
		stub(tool, sys.argv[1:])
	else:
		with tempfile.TemporaryDirectory(prefix="retriever-release-") as directory:
			test(Path(directory))
