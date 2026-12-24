#!/usr/bin/env python3
"""Локальная проверка .github/release.sh с заглушками GitHub, Docker и Cosign."""

import hashlib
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
APK = "retriever-android.apk"
DESKTOP = {f"retriever-desktop-linux-{arch}.{fmt}" for arch in ("amd64", "arm64")
	for fmt in ("AppImage", "deb", "rpm")}
MACOS = {f"retriever-desktop-macos-{arch}.dmg" for arch in ("amd64", "arm64")}
WINDOWS = {"retriever-desktop-windows-amd64.msi", "retriever-desktop-windows-amd64-portable.exe"}
DESKTOP.update(WINDOWS)

def packages(macos):
	return DESKTOP | MACOS if macos else DESKTOP


def signed(macos):
	return {"retriever-linux-amd64", "retriever-linux-arm64", "install.sh", "SHA256SUMS", APK} | packages(macos)


def checksums(macos):
	return (signed(macos) - {"SHA256SUMS"}) | {"LICENSE", "THIRD_PARTY_NOTICES", "image-size.json"}


def stub(tool, args):
	root = Path(os.environ["HOME"])
	tag = os.environ["GITHUB_REF_NAME"]
	versioned = IMAGE + ":" + tag[1:]
	flag = os.environ.get("BUILD_MACOS", "false")
	macos = flag == "true"
	languages = os.environ.get("MULTILINGUAL_NOTES", "false")

	def option(name):
		return args[args.index(name) + 1]

	def record(event):
		with (root / "events").open("a") as log:
			print(event, file=log)
		if event == os.environ["FAIL"]:
			sys.exit(42)

	if tool == "git":
		ref = "refs/tags/v1.10.0"
		if args[:3] == ["show-ref", "--verify", "--quiet"]:
			if args[3] == "refs/remotes/origin/v1.10.0":
				sys.exit(0 if os.environ["BRANCH_COLLISION"] else 1)
			assert args[3] == ref
			sys.exit(0 if os.environ["TAG_COMMIT"] else 1)
		assert args == ["rev-parse", "--verify", ref + "^{commit}"]
		print(os.environ["TAG_COMMIT"])
	elif tool == "gh" and args[:3] == ["api", "--method", "POST"]:
		repo = "repos/Owner/Retriever"
		if args[3] == f"{repo}/git/refs":
			assert args[4:] == ["-f", "ref=refs/tags/v1.10.0", "-f", f"sha={SHA}", "--silent"]
			record("create-tag")
		else:
			assert args[3] == f"{repo}/actions/workflows/build.yml/dispatches"
			assert option("-f") == "ref=v1.10.0"
			assert option("-F") == f"inputs[build_macos]={flag}"
			assert f"inputs[multilingual_notes]={languages}" in args
			assert option("--jq") == ".html_url"
			record("dispatch")
			print("https://github.invalid/Owner/Retriever/actions/runs/42")
	elif tool == "gh" and args[0] == "api":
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
			assets = checksums(macos) | {"SHA256SUMS"} | {n + ".sigstore.json" for n in signed(macos)}
			assert {p.name for p in files} == assets and all(p.is_file() for p in files)
			record("upload")
		else:
			notes = Path(option("--notes-file")).read_text()
			temporary = os.environ["ANDROID_SIGNING"] == "temporary"
			assert ("временным ключом" in notes and "теряются локальные профили" in notes) == temporary
			assert ("temporary signing key" in notes and "deletes local profiles" in notes) == (temporary and languages == "true")
			assert ("临时密钥" in notes and "删除本地配置" in notes) == (temporary and languages == "true")
			if languages == "true":
				base = f"https://github.invalid/Owner/Retriever/blob/{tag}/"
				for lang, file in [("Русский", "CHANGELOG.md"), ("English", "CHANGELOG.en.md"), ("简体中文", "CHANGELOG.zh-CN.md")]:
					assert f"## [{lang}]({base}{file}#1100)" in notes
				assert f"- Изменения {tag}" in notes and f"- [Guide]({base}docs/en/configuration.md#dns)" in notes
				assert "- [更新](https://example.org/notes)" in notes and "1.11.0" not in notes
				assert notes.endswith(f"<!-- retriever {SHA} -->\n<!-- retriever macos={flag} -->\n")
			else:
				body = notes.split("\n\n", 1)[1] if temporary else notes
				assert body.strip() == f"- Изменения {tag}\n\n<!-- retriever {SHA} -->\n<!-- retriever macos={flag} -->", notes
			(root / "notes").write_text(notes)
			if args[1] == "create":
				assert "--draft" in args and "--verify-tag" in args
				record("draft")
			else:
				assert args[1] == "edit" and "--draft=false" in args
				record(next(a for a in args if a.startswith("--latest=")))
	elif tool == "cosign":
		if args[0] == "sign-blob":
			assert args[-1] in signed(macos) and option("--bundle") == args[-1] + ".sigstore.json"
			if os.environ["FAIL"] == "sign-apk" and args[-1] == APK:
				record("sign-apk")
			if os.environ["FAIL"] == "sign-package" and args[-1] in packages(macos):
				record("sign-package")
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
		assert not any(Path(args[-1]).glob("retriever-desktop-*"))
		assert not any(Path(args[-1]).rglob("*.apk"))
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
	for name in ("gh", "git", "docker", "cosign"):
		shutil.copyfile(__file__, bin_dir / name)
		(bin_dir / name).chmod(0o700)
	for name in ("install.sh", "LICENSE", "THIRD_PARTY_NOTICES"):
		(root / name).write_text(name)
	(root / "CHANGELOG.md").write_text(
		"## 1.11.0\n\n- Другая версия\n\n## 1.10.0\n\n- Изменения v1.10.0\n"
		"## 1.9.9\n\n- Изменения v1.9.9\n## 1.9.8\n\n- Ещё одна версия\n## 1.9.7\n\n")
	tag = "v1.10.0"
	first = [release("v1.9.8"), release("v8.0.0", draft=True),
		release("v9.0.0", prerelease=True), release("v7.0.0-rc.1")]

	def matrix(flag=None):
		env = dict(PATH=str(bin_dir))
		if flag is not None:
			env["BUILD_MACOS"] = flag
		result = subprocess.run(["bash", script, "--desktop-matrix"], cwd=root, env=env,
			capture_output=True, text=True, timeout=20, check=True)
		return json.loads(result.stdout)["include"]

	common = [
		dict(os="linux", arch="amd64", runner="ubuntu-24.04"),
		dict(os="linux", arch="arm64", runner="ubuntu-24.04-arm"),
		dict(os="windows", arch="amd64", runner="windows-2025"),
	]
	assert matrix() == matrix("false") == common
	assert matrix("true") == common + [
		dict(os="macos", arch="amd64", runner="macos-15-intel"),
		dict(os="macos", arch="arm64", runner="macos-15"),
	]

	def run(expected, *existing, fail="", version=tag, rejected=False, missing="", macos=False, extra=False,
			multilingual=False, signing="permanent", apk="signed"):
		# Каждый повтор получает чистый dist, как на новом раннере.
		dist = root / "dist"
		if dist.exists():
			shutil.rmtree(dist)
		dist.mkdir()
		for arch in ("amd64", "arm64"):
			(dist / ("retriever-linux-" + arch)).write_text(arch)
		desktop = root / "desktop-dist"
		if desktop.exists():
			shutil.rmtree(desktop)
		desktop.mkdir()
		for name in (packages(macos or extra) | {"unexpected.exe"}) - {missing}:
			(desktop / name).write_text(name)
		android = root / "android-dist"
		if android.exists():
			shutil.rmtree(android)
		android.mkdir()
		(android / "unexpected.apk").write_text("extra")
		if apk == "link":
			(android / APK).symlink_to(android / "unexpected.apk")
		elif missing != APK:
			(android / APK).write_text(apk)
		events = root / "events"
		events.write_text("")
		env = dict(PATH=str(bin_dir), HOME=str(root), TMPDIR=str(root), GH_TOKEN="test",
			GITHUB_REPOSITORY="Owner/Retriever", GITHUB_ACTOR="test", GITHUB_SHA=SHA,
			GITHUB_REF_NAME=version, GITHUB_SERVER_URL="https://github.invalid",
			PAGES=json.dumps([first, existing]), FAIL=fail, BUILD_MACOS=str(macos).lower(),
			MULTILINGUAL_NOTES=str(multilingual).lower(), ANDROID_SIGNING=signing)
		result = subprocess.run(["bash", script], cwd=root, env=env, capture_output=True,
			text=True, timeout=20)
		actual = events.read_text().splitlines()
		assert actual == expected.split(), (version, fail, actual, result.stderr)
		assert bool(result.returncode) == bool(fail or rejected), (version, fail, result.stderr)
		if "upload" in actual:
			assert (dist / APK).read_text() == apk
			assert json.loads((dist / "image-size.json").read_text())["message"] == "1.3 MiB"
			sums = (dist / "SHA256SUMS").read_text().splitlines()
			assert len(sums) == len(checksums(macos))
			assert set(sums) == {
				f"{hashlib.sha256((dist / name).read_bytes()).hexdigest()}  {name}" for name in checksums(macos)
			}

	(root / "desktop").mkdir()

	def manual(expected, *, commit="", version="1.10.0", desktop=None, collision="", fail="", rejected=False, flag=None, multilingual="false"):
		(root / "desktop/Cargo.toml").write_text(f'[package]\nversion = "{desktop if desktop is not None else version}"\n')
		(root / "Cargo.toml").write_text(f'[package]\nversion = "{version}"\n')
		events = root / "events"
		summary = root / "summary"
		events.write_text("")
		summary.write_text("")
		env = dict(PATH=str(bin_dir), HOME=str(root), TMPDIR=str(root), GH_TOKEN="test",
			GITHUB_REPOSITORY="Owner/Retriever", GITHUB_SHA=SHA, GITHUB_REF_NAME="release/next",
			GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REF_TYPE="branch",
			GITHUB_SERVER_URL="https://github.invalid", GITHUB_STEP_SUMMARY=str(summary),
			TAG_COMMIT=commit, BRANCH_COLLISION=collision, FAIL=fail, MULTILINGUAL_NOTES=multilingual)
		if flag is not None:
			env["BUILD_MACOS"] = flag
		result = subprocess.run(["bash", script, "--dispatch"], cwd=root, env=env,
			capture_output=True, text=True, timeout=20)
		assert events.read_text().splitlines() == expected.split(), result.stderr
		assert bool(result.returncode) == bool(fail or rejected), (version, result.stderr)
		if not result.returncode:
			assert "v1.10.0" in summary.read_text() and "/actions/runs/42" in summary.read_text()
			assert (flag or "false") in summary.read_text()
		else:
			assert not summary.read_text()

	manual("", desktop="1.9.9", rejected=True)
	manual("", desktop="1.10.1", commit=SHA, rejected=True)
	manual("create-tag dispatch")
	manual("create-tag dispatch", flag="false")
	manual("create-tag dispatch", flag="true")
	manual("dispatch", flag="true", commit=SHA)
	manual("", flag="yes", rejected=True)
	manual("dispatch", commit=SHA)
	manual("", commit="d" * 40, rejected=True)
	manual("", collision="yes", rejected=True)
	for invalid in ["1.9.7", "1.12.0", "1.10.0-beta", "1.2", "v1.10.0"]:
		manual("", version=invalid, rejected=True)
	manual("create-tag", fail="create-tag")
	manual("create-tag dispatch", fail="dispatch")
	manual("dispatch", commit=SHA)

	manual("", multilingual="yes", rejected=True)
	manual("", multilingual="true", rejected=True)
	(root / "CHANGELOG.en.md").write_text("## 1.10.0\n\n- [Guide](docs/en/configuration.md#dns)\n")
	zh = root / "CHANGELOG.zh-CN.md"
	for invalid in ["## 1.10.0\n\n## 1.11.0\n- a", "## 1.10.0\n- a\n## 1.10.0\n- b"]:
		zh.write_text(invalid)
		manual("", multilingual="true", rejected=True)
		run("", multilingual=True, rejected=True)
	zh.write_text("## 1.11.0\n- 1.11.0\n## 1.10.0\n\n- [更新](https://example.org/notes)\n")
	manual("create-tag dispatch", multilingual="true", flag="true")

	build = "api login build sign"
	run(build + " draft upload --latest=true latest", multilingual=True)
	retry = "api login inspect verify"
	run("", version="v1.12.0", rejected=True)
	run("", version="v1.9.7", rejected=True)
	run("api", fail="api")
	run("api", release(tag, draft=True, body="<!-- retriever another -->"), rejected=True)
	for package in MACOS:
		run("api", missing=package, macos=True, rejected=True)
	run("api", signing="", rejected=True)
	run("api", signing="invalid", rejected=True)
	run("api", missing=APK, rejected=True)
	run("api", apk="", rejected=True)
	run("api", apk="link", rejected=True)
	run(build + " sign-apk", fail="sign-apk")
	for multilingual in (False, True):
		run(build + " draft upload --latest=true latest", signing="temporary", multilingual=multilingual)
	run(build + " sign-package", fail="sign-package")
	run(build + " draft upload --latest=true latest", extra=True)
	for macos in (False, True):
		for package in WINDOWS | {"retriever-desktop-linux-amd64.rpm"}:
			run("api", missing=package, macos=macos, rejected=True)
		run(build + " draft upload --latest=true latest", macos=macos)
		run(build + " draft upload", fail="upload", macos=macos)
		notes = (root / "notes").read_text()
		draft = release(tag, True, notes)
		run("api", draft, macos=not macos, rejected=True)
		run("api", draft, macos=macos, missing=APK, rejected=True)
		run(build + " upload --latest=true latest", draft, fail="latest", macos=macos)
		published = release(tag, body=notes)
		run(retry, published, fail="verify", macos=macos)
		run(retry + " latest", published, missing="retriever-desktop-macos-amd64.dmg", macos=macos)
		run(retry + " latest", published, macos=not macos)
		run(retry + " latest", published, missing=APK, signing="")
	run(build + " draft upload --latest=false", published, version="v1.9.9")
	print("Release checks passed")


if __name__ == "__main__":
	tool = Path(sys.argv[0]).name
	if tool in ("gh", "git", "docker", "cosign"):
		stub(tool, sys.argv[1:])
	else:
		with tempfile.TemporaryDirectory(prefix="retriever-release-") as directory:
			test(Path(directory))
