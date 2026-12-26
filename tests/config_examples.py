#!/usr/bin/env python3
"""Сверка YAML и .env из examples/configs без запуска служб или контейнеров."""

import argparse
import base64
import secrets
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import yaml


EXAMPLES = Path(__file__).resolve().parents[1] / "examples" / "configs"
VARIABLE = re.compile(r"\$\{([a-zA-Z_]\w*)\}")
PASSTHROUGH = {
	"ssh-server-host-key": ["SSH_CLIENT_KEY", "SSH_SERVER_HOST_KEY"],
	"ssh-known-hosts-content": ["SSH_CLIENT_KEY", "SSH_KNOWN_HOSTS_CONTENT"],
}


def run(root, env, *args):
	return subprocess.run(args, cwd=root, env=env, capture_output=True, check=True,
		text=True, timeout=20).stdout


def fixtures(root):
	env = {"HOME": str(root), "PATH": os.environ["PATH"]}
	for name in ("host", "client", "second-client"):
		run(root, env, "ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture", "-f", name)
	public = (root / "host.pub").read_text().strip()
	(root / "known_hosts").write_text(f"ssh.example.org {public}\n[ssh.example.org]:2222 {public}\n")
	run(root, env, "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
		"-subj", "/CN=mirror.example.org", "-keyout", "tls.key", "-out", "tls.crt")
	return {
		**env, "SSH_HOST": "ssh.example.org", "SSH_USER": "relay",
		"SSH_KEY": str(root / "client"), "SSH_KNOWN_HOSTS": str(root / "known_hosts"),
		"SSH_HOST_KEY": str(root / "host"), "SSH_AUTHORIZED_KEYS": str(root / "client.pub"),
		"SSH_SERVER_HOST_KEY": public, "SSH_CLIENT_KEY": (root / "client").read_text(),
		"SSH_KNOWN_HOSTS_CONTENT": (root / "known_hosts").read_text(),
		"SSH_HOST_KEY_CONTENT": (root / "host").read_text(),
		"SSH_AUTHORIZED_KEYS_CONTENT": (root / "client.pub").read_text() + (root / "second-client.pub").read_text(),
		"TLS_CERT": str(root / "tls.crt"), "TLS_KEY": str(root / "tls.key"),
		"TELEGRAM_TOKEN": "123456789:mock-not-a-real-token", "TELEGRAM_ADMIN_ID": "123456789",
		"INSTANCE_NAME": "test-eu-01", "SERVER_IP": "192.0.2.33",
		"SMART_DNS_DOMAIN": "dns.example.org", "SMART_DNS_IP": "192.0.2.123",
		"SMART_DNS_CERT": str(root / "tls.crt"), "SMART_DNS_KEY": str(root / "tls.key"),
		"MIRROR_URL": "https://mirror.example.org", "MIRROR_DOMAIN": "mirror.example.org",
		"PROXY_DOMAIN": "proxy.example.org", "UPSTREAM_ADDRESS": "upstream.example.org:443",
		"SITE_DIRECTORY": str(EXAMPLES.parent / "site"), "VLESS_DOMAIN": "vless.example.org",
		"REALITY_SERVER_NAME": "site.example.org", "REALITY_TARGET": "127.0.0.1:9443",
		"REALITY_PRIVATE_KEY": base64.urlsafe_b64encode(secrets.token_bytes(32)).decode().rstrip("="),
		"REALITY_PUBLIC_KEY": base64.urlsafe_b64encode(secrets.token_bytes(32)).decode().rstrip("="),
		"REALITY_SHORT_ID": "0102030405060708",
		"VLESS_UUID": "e1bced4f-4bdb-40bc-bd80-fa866c51a079",
		"REVERSE_LISTEN": "127.0.0.1:18080", "MIRROR_PASSWORD": "mock-mirror+=_",
		"METRICS_PASSWORD": "mock-metrics+=_",
		"UPSTREAM_PASSWORD": "mock-upstream+=_", "PROXY_PASSWORD": "mock-proxy+=_",
	}


def expand(value, env):
	if isinstance(value, dict):
		return {key: expand(item, env) for key, item in value.items()}
	if isinstance(value, list):
		return [expand(item, env) for item in value]
	if isinstance(value, str):
		return VARIABLE.sub(lambda match: env[match[1]], value)
	return value


def decode(values):
	# В SSH-выходах Retriever подставляет ключи после разбора списка.
	config = {}
	for key, value in values.items():
		if not key.startswith("RETR_"):
			continue
		path = re.sub(r"_([a-z])", lambda m: m[1].upper(), key[5:].lower().replace("__", "."))
		*parents, field = path.split(".")
		node = config
		for parent in parents:
			node = node.setdefault(parent, {})
		if field in ("uuid", "privateKey", "publicKey", "shortId", "username", "password", "token", "hostKeyContent", "authorizedKeysContent"):
			node[field] = value
		else:
			node[field] = yaml.safe_load(value)
	for upstream in config.get("upstreams", []):
		for field in ("privateKeyContent", "knownHostsContent", "serverHostKey"):
			if field in upstream:
				upstream[field] = expand(upstream[field], values)
	return config


def read_env(root, env, path, mode):
	passthrough = PASSTHROUGH.get(path.stem, [])
	if mode == "compose":
		service = {"image": "retriever:local", "env_file": [str(path)]}
		if passthrough:
			service["environment"] = passthrough
		(root / "compose.yaml").write_text(yaml.safe_dump({"services": {"probe": service}}))
		output = run(root, env, "docker", "compose", "-p", "retriever-examples", "-f",
			"compose.yaml", "config", "--format", "json")
		# В выводе compose config знаки доллара удвоены для повторного чтения файла.
		raw = json.loads(output)["services"]["probe"]["environment"]
		values = {k: v.replace("$$", "$") for k, v in raw.items()}
	else:
		output = run(root, env, mode, "-ec", 'set -a; . "$1"; set +a; env -0', "probe", path)
		raw = dict(pair.split("=", 1) for pair in output.split("\0") if pair)
		values = {k: v for k, v in raw.items() if k.startswith("RETR_") or k in passthrough}
	if {k for k in values if not k.startswith("RETR_")} != set(passthrough):
		raise ValueError
	for name in passthrough:
		if values[name] != env[name] or values[name] in values["RETR_UPSTREAMS"]:
			raise ValueError
	return values


def check(binary, root, env, path):
	mode = "yaml"
	try:
		text = path.read_text()
		# В каждую проверку передаём только переменные примера, без ключей другой стороны.
		inputs = {name: env[name] for name in VARIABLE.findall(text)}
		run(root, inputs, binary, "check", "-c", path)
		expected = expand(yaml.safe_load(text), inputs)
		shell_env = {"HOME": env["HOME"], "PATH": env["PATH"], **inputs}
		for mode in ("sh", "bash", "compose"):
			values = read_env(root, shell_env, path.with_suffix(".env"), mode)
			run(root, values, binary, "check")
			if json.dumps(decode(values), sort_keys=True) != json.dumps(expected, sort_keys=True):
				print(f"{path.stem}: {mode} differs from YAML", file=sys.stderr)
				return False
	except (OSError, ValueError, TypeError, KeyError, AttributeError, yaml.YAMLError,
			subprocess.SubprocessError) as error:
		# В stderr дочерней команды и сообщениях парсера могут быть пароли.
		print(f"{path.stem}: {mode} failed ({type(error).__name__})", file=sys.stderr)
		return False
	return True


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--binary", type=Path, default=Path("target/release/retriever"))
	binary = parser.parse_args().binary.resolve()
	if not binary.is_file() or not os.access(binary, os.X_OK):
		parser.error(f"Executable not found: {binary}")
	paths = sorted(EXAMPLES.glob("*.yaml"))
	missing = {path.with_suffix(".env") for path in paths} ^ set(EXAMPLES.glob("*.env"))
	if missing:
		parser.error("Missing YAML or .env counterpart for: " + ", ".join(sorted(p.stem for p in missing)))
	if not paths:
		parser.error("No configuration examples found")
	with tempfile.TemporaryDirectory(prefix="retriever-configs-") as directory:
		root = Path(directory)
		env = fixtures(root)
		failures = sum(not check(binary, root, env, path) for path in paths)
	print(f"Configuration pairs: {len(paths)}, failed: {failures} (YAML, sh, bash, Compose)")
	return int(failures != 0)


if __name__ == "__main__":
	sys.exit(main())
