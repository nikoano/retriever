#!/usr/bin/env python3
"""Проверка examples/values.yaml и пар YAML/.env без запуска служб и контейнеров."""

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
from jsonschema import Draft202012Validator


EXAMPLES = Path(__file__).resolve().parents[1] / "examples" / "configs"
VARIABLE = re.compile(r"\$\{([a-zA-Z_]\w*)\}")
TURN_SERVER = ["TURN_SERVER_PRIVATE_KEY", "TURN_CLIENT_PUBLIC_KEY"]
TURN_CLIENT = ["TURN_PEER", "TURN_CLIENT_PRIVATE_KEY", "TURN_SERVER_PUBLIC_KEY"]
TURN_AUTH = [*TURN_CLIENT, "TURN_ADDRESS", "TURN_USERNAME", "TURN_PASSWORD"]
PASSTHROUGH = {
	"telegram-web": ["TG_WEB_SECRET_1", "TG_WEB_SECRET_2"],
	"shared-sni": ["TG_WEB_SECRET_1", "TG_WEB_SECRET_2"],
	"multi-mixed": ["PROXY_PASSWORD"],
	"ssh-https-relay": ["HTTPS_RELAY_PASSWORD"],
	"ssh-server-host-key": ["SSH_CLIENT_KEY", "SSH_SERVER_HOST_KEY"],
	"ssh-known-hosts-content": ["SSH_CLIENT_KEY", "SSH_KNOWN_HOSTS_CONTENT"],
	"turn-server": TURN_SERVER,
	"turn-server-tcp": TURN_SERVER,
	"turn-ssh": TURN_AUTH,
	"turn-udp": TURN_AUTH,
	"turn-meeting": [*TURN_CLIENT, "TURN_MEETING_LINK"],
}


def run(root, env, *args):
	return subprocess.run(args, cwd=root, env=env, capture_output=True, check=True,
		text=True, timeout=20).stdout


def fixtures(root, binary):
	env = {"HOME": str(root), "PATH": os.environ["PATH"]}
	turn = {}
	for side in ("CLIENT", "SERVER"):
		output = run(root, env, binary, "turn-keypair")
		pair = dict(line.split("=", 1) for line in output.splitlines())
		for kind in ("PRIVATE", "PUBLIC"):
			turn[f"TURN_{side}_{kind}_KEY"] = pair[f"TURN_{kind}_KEY"]
	for name in ("host", "client", "second-client"):
		run(root, env, "ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture", "-f", name)
	public = (root / "host.pub").read_text().strip()
	hosts = {f"SSH_HOST_{name.upper()}": f"{name}.example.org" for name in ("de", "fi", "nl", "us")}
	(root / "known_hosts").write_text(f"ssh.example.org {public}\n[ssh.example.org]:2222 {public}\n" +
		"".join(f"[{host}]:2222 {public}\n" for host in hosts.values()))
	run(root, env, "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
		"-subj", "/CN=mirror.example.org", "-keyout", "tls.key", "-out", "tls.crt")
	return {
		**env, **hosts, **turn, "SSH_HOST": "ssh.example.org", "SSH_USER": "relay",
		"SSH_KEY": str(root / "client"), "SSH_KNOWN_HOSTS": str(root / "known_hosts"),
		"SSH_HOST_KEY": str(root / "host"), "SSH_AUTHORIZED_KEYS": str(root / "client.pub"),
		"SSH_SERVER_HOST_KEY": public, "SSH_CLIENT_KEY": (root / "client").read_text(),
		"SSH_KNOWN_HOSTS_CONTENT": (root / "known_hosts").read_text(),
		"SSH_HOST_KEY_CONTENT": (root / "host").read_text(),
		"SSH_AUTHORIZED_KEYS_CONTENT": (root / "client.pub").read_text() + (root / "second-client.pub").read_text(),
		"TLS_CERT": str(root / "tls.crt"), "TLS_KEY": str(root / "tls.key"),
		"TELEGRAM_TOKEN": "123456789:mock-not-a-real-token", "TELEGRAM_ADMIN_ID": "123456789",
		"LAN_IP": "192.168.1.50", "CATALOG_TOKEN": "fixture-catalog-private", "GUEST_TOKEN": "fixture-catalog-guest",
		"HUB_URL": "https://hub.example.org:9200", "BRANCH_TOKEN": "fixture-branch-management-token",
		"DESKTOP_TOKEN": "fixture-desktop-management-token", "AGENT_TOKEN": "fixture-nested-agent-token",
		"INSTANCE_NAME": "test-eu-01", "SERVER_IP": "192.0.2.33",
		"SMART_DNS_DOMAIN": "dns.example.org", "SMART_DNS_IP": "192.0.2.123",
		"SMART_DNS_CERT": str(root / "tls.crt"), "SMART_DNS_KEY": str(root / "tls.key"),
		"MIRROR_URL": "https://mirror.example.org", "MIRROR_DOMAIN": "mirror.example.org",
		"TG_WEB_DOMAIN": "tg.example.org", "TG_WEB_DOMAIN_2": "laptop.example.org",
		"TG_WEB_SECRET_1": "dd" + secrets.token_hex(16), "TG_WEB_SECRET_2": "dd" + secrets.token_hex(16),
		"PROXY_DOMAIN": "proxy.example.org", "UPSTREAM_ADDRESS": "upstream.example.org:443",
		"SITE_DIRECTORY": str(EXAMPLES.parent / "site"), "VLESS_DOMAIN": "vless.example.org",
		"REALITY_SERVER_NAME": "site.example.org", "REALITY_TARGET": "127.0.0.1:9443",
		"REALITY_PRIVATE_KEY": base64.urlsafe_b64encode(secrets.token_bytes(32)).decode().rstrip("="),
		"REALITY_PUBLIC_KEY": base64.urlsafe_b64encode(secrets.token_bytes(32)).decode().rstrip("="),
		"REALITY_SHORT_ID": "0102030405060708",
		"VLESS_UUID": "e1bced4f-4bdb-40bc-bd80-fa866c51a079",
		"REVERSE_LISTEN": "127.0.0.1:18080", "MIRROR_PASSWORD": "mock-mirror+=_",
		"METRICS_PASSWORD": "mock-metrics+=_", "DASHBOARD_PASSWORD": "mock-dashboard+=_",
		"TUNNEL_TARGET": "db.example.org:5432",
		"HTTPS_RELAY_ADDRESS": "edge.example.org:443", "HTTPS_RELAY_IP": "192.0.2.61",
		"HTTPS_RELAY_PASSWORD": "mock-relay,'}: value # ${LITERAL}",
		"TURN_ADDRESS": "turn.example.org:3478", "TURN_PEER": "192.0.2.10:56000",
		"TURN_USERNAME": "fixture-user", "TURN_PASSWORD": "mock-turn,'}: value # ${LITERAL}",
		"TURN_MEETING_LINK": "https://vk.com/call/join/fixture-meeting",
		"UPSTREAM_PASSWORD": "mock-upstream+=_", "PROXY_PASSWORD": "mock-proxy+=_",
		"REGISTRY_PASSWORD": "mock-registry+=_", "REGISTRY_CA": str(root / "tls.crt"),
		"NPM_TOKEN": "mock-token", "VLESS_TLS_ADDRESS": "vless.example.org:443",
		"VLESS_REALITY_ADDRESS": "reality.example.org:443",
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
	# В списках Retriever подставляет ключи и пароли после разбора YAML.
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
		auth = upstream.get("httpsRelay", {}).get("auth", {})
		if "password" in auth:
			auth["password"] = expand(auth["password"], values)
		if "turnRelay" in upstream:
			upstream["turnRelay"] = expand(upstream["turnRelay"], values)
	for listener in config.get("listeners", []):
		if listener["type"] == "telegramWeb":
			listener["keys"] = expand(listener["keys"], values)
		if listener["type"] == "turnServer":
			for field in ("privateKeyContent", "publicKey"):
				listener[field] = expand(listener[field], values)
		if "turnRelay" in listener:
			listener["turnRelay"] = expand(listener["turnRelay"], values)
		auth = listener.get("auth", {})
		if "password" in auth:
			auth["password"] = expand(auth["password"], values)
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
		if values[name] != env[name] or any(values[name] in values.get(field, "")
				for field in ("RETR_UPSTREAMS", "RETR_LISTENERS")):
			raise ValueError
	return values


def schema_for(binary, root):
	# Генерация схемы не должна зависеть от локальной конфигурации или её секретов.
	text = run(root, {"RETR_CONFIG": "/does-not-exist", "RETR_MIRROR__AUTH__PASSWORD": "schema-sentinel"}, binary, "generate-schema")
	if "schema-sentinel" in text:
		raise RuntimeError("Конфигурация попала в схему")
	schema = json.loads(text)
	Draft202012Validator.check_schema(schema)
	validator = Draft202012Validator(schema)
	web = yaml.safe_load((EXAMPLES / "telegram-web.yaml").read_text())["listeners"][0]
	for invalid in ({"keys": []}, {"secret": "dd" + "0" * 32}, {"keys": [{"name": "a", "secret": "invalid"}]}, {"carrier": "http"}, {"limits": {"maxStreams": 129}}, {"limits": {"maxSessions": 0}},
			{"limits": {"maxOpensPerSecond": -1}}, {"limits": {"maxPendingBootstraps": 65536}}):
		if validator.is_valid({"listeners": [{**web, **invalid}]}):
			raise RuntimeError(f"Схема приняла неверные настройки Telegram WEB {invalid}")
	turn = yaml.safe_load((EXAMPLES / "turn-ssh.yaml").read_text())["upstreams"][0]["turnRelay"]
	for invalid in [
		{"upstreams": [{"type": "ssh", "host": "a", "username": "u", "agent": True, "privateKey": "key"}]},
		{"upstreams": [{"type": "direct", "httpsRelay": {"address": "edge.test:443"}}]},
		{"upstreams": [{"type": "socks5", "address": "server:1080", "httpsRelay": None}]},
		{"upstreams": [{"type": "http", "address": "server:80", "httpsRelay": {"ip": "192.0.2.1"}}]},
		{"upstreams": [{"type": "https", "address": "server:443", "httpsRelay": {"address": "edge.test:443", "auth": {"username": "u"}}}]},
		{"upstreams": [{"type": "direct", "turnRelay": turn}]},
		{"upstreams": [{"type": "vless", "address": "server:443", "uuid": "id", "flow": "xtls-rprx-vision", "turnRelay": turn}]},
		{"upstreams": [{"type": "vless", "address": "server:443", "uuid": "id", "reality": {"publicKey": "key", "shortId": "00"}, "turnRelay": turn}]},
		{"listeners": [{"name": "local", "type": "unknown"}]},
		{"listeners": [{"name": "local", "type": "turnUdp", "listen": "127.0.0.1:9000"}]},
		{"listeners": [{"name": "local", "type": "turnUdp", "listen": "127.0.0.1:9000",
			"turnRelay": {**turn, "transport": "udp", "caFile": "roots.pem"}}]},
		{"listeners": [{"name": "receiver", "type": "turnServer", "listen": "0.0.0.0:56000",
			"protocol": "udp", "target": "127.0.0.1:51820", "privateKeyContent": "only-local-key"}]},
		{"listeners": [{"name": "receiver", "type": "turnServer", "listen": "0.0.0.0:56000",
			"protocol": "udp", "target": "127.0.0.1:51820", "privateKeyContent": "local-key",
			"publicKey": "peer-key", "via": ["local"]}]},
		{"socks": {"listen": "127.0.0.1:7777", "udp": "not-bool"}},
		{"cache": {"enabled": True}},
		{"updates": {"transport":"direct","via":["relay"]}},
		{"updates": {"transport":"invalid"}},
		{"updates": {"via":[]}},
		{"updates": {"auth":{"username":"user","password":"fixture"}}},
		{"management": {"hub": {"listen": "127.0.0.1:9200", "readers":[]}}},
		{"management": {"hub": {"listen": "127.0.0.1:9200", "readers":[{"name":"test","token":"test-key"}]}}},
		{"management": {"hub": {"listen": "127.0.0.1:9200", "clients":[{"name":"test","token":"test-key"}],
			"services":[{"name":"home","url":"https://mirror.test","type":"mirror","password":"hidden"}]}}},
		{"management": {"agent": {"url": "https://hub.test", "token": "test-key", "allowControl": True}}},
		{"management": {"agent": {"url": "https://hub.test", "token": "test-key", "role": "control", "profiles": {"a": {}}}}},
		{"management": {"agent": {"url": "https://hub.test", "token": "test-key", "role": "admin", "profiles": {"a": {"management": {}}}}}},
		{"mirror": {"publicUrl": "https://mirror.test", "listen": "127.0.0.1:443", "sources": {"npm": {"team": {
			"url": "https://repo.test/", "host": "npm.mirror.test", "port": 5555}}}}},
		{"mirror": {"publicUrl": "https://mirror.test", "listen": "127.0.0.1:443", "sources": {"oci": {"team": {
			"url": "https://repo.test/", "port": 5555, "auth": {"mode": "anonymous"}, "push": True}}}}},
	]:
		if validator.is_valid(invalid):
			raise RuntimeError(f"Схема приняла неверный пример {invalid}")
	return validator


def verify_schema(validator, value):
	error = next(validator.iter_errors(value), None)
	if error is not None:
		print("schema", error.json_path, error.validator, file=sys.stderr)
		raise ValueError("Конфигурация не соответствует схеме")


def accepts(binary, root, env, *args):
	result = subprocess.run([binary, "check", *args], cwd=root, env=env, capture_output=True,
		text=True, timeout=20)
	output = result.stdout + result.stderr
	for name in ("TG_WEB_SECRET_1", "TG_WEB_SECRET_2", "TURN_CLIENT_PRIVATE_KEY", "TURN_SERVER_PRIVATE_KEY", "TURN_PASSWORD", "TURN_MEETING_LINK"):
		if env.get(name) and env[name] in output:
			raise ValueError(f"В вывод check попало значение {name}")
	if any(marker in output for marker in ("fixture-meeting", "12345678901234", "mock-turn")):
		raise ValueError("В вывод check попала часть секрета TURN")
	if result.returncode not in (0, 1):
		result.check_returncode()
	return result.returncode == 0


def check_turn(binary, root, env, validator):
	# Дополняем пару примеров SSH другими протоколами, не открывая соединений.
	receiver = yaml.safe_load((EXAMPLES / "turn-server-tcp.yaml").read_text())["listeners"][0]
	relay = yaml.safe_load((EXAMPLES / "turn-ssh.yaml").read_text())["upstreams"][0]["turnRelay"]
	path = root / "turn.yaml"

	def probe(case, config, expected, invite=None):
		text = yaml.safe_dump(config)
		inputs = {name: env[name] for name in VARIABLE.findall(text)}
		if invite is not None:
			inputs["TURN_MEETING_LINK"] = invite
		path.write_text(text)
		accepted = accepts(binary, root, inputs, "-c", path)
		if accepted != expected:
			raise RuntimeError(f"Неожиданный результат check для {case}")
		if validator.is_valid(expand(config, inputs)) != expected:
			raise RuntimeError(f"Неожиданный результат проверки схемы для {case}")
		return inputs

	probe("turnServer/socks5", {"listeners": [{**receiver, "protocol": "socks5", "target": "127.0.0.1:1080"}]}, True)
	meeting = yaml.safe_load((EXAMPLES / "turn-meeting.yaml").read_text())["upstreams"][0]["turnRelay"]

	def udp(turn):
		return {"listeners": [{"name": "local", "type": "turnUdp", "listen": "127.0.0.1:9000", "turnRelay": turn}]}

	for name in meeting:
		probe(f"meeting/missing-{name}", udp({k: v for k, v in meeting.items() if k != name}), False)
	probe("meeting/unknown-provider", udp({**meeting, "provider": "unknown"}), False)
	probe("static/no-auth", udp({k: v for k, v in relay.items() if k != "auth"}), False)
	for name, value in {
		"address": relay["address"], "ip": "192.0.2.6", "auth": relay["auth"],
		"caFile": env["TLS_CERT"], "transport": "udp", "credentials": {"token": "${TURN_PASSWORD}"},
	}.items():
		probe(f"meeting/extra-{name}", udp({**meeting, name: value}), False)
	for name in ("provider", "meetingLink", "credentials"):
		probe(f"static/extra-{name}", udp({**relay, name: meeting.get(name, {})}), False)

	vk = env["TURN_MEETING_LINK"]
	telemost = "https://telemost.yandex.ru/j/12345678901234"
	for provider, first, second, wrong in [
		("vk", vk, vk.replace("vk.com", "vk.ru"), telemost),
		("telemost", telemost, telemost.replace("yandex.ru", "yandex.com"), vk),
	]:
		doc = udp({**meeting, "provider": provider})
		probe(f"meeting/{provider}", doc, True, first)
		inputs = probe(f"meeting/{provider}/alternate", doc, True, second)
		listener_env = {**inputs, "RETR_LISTENERS": json.dumps(doc["listeners"])}
		if not accepts(binary, root, listener_env):
			raise RuntimeError(f"check не принял приглашение {provider} в RETR_LISTENERS")
		# Соответствие ссылки площадке и формат URL проверяет сам CLI.
		limit = first.ljust(2048, "a")
		if not accepts(binary, root, {**inputs, "TURN_MEETING_LINK": limit}, "-c", path):
			raise RuntimeError(f"check не принял приглашение {provider} длиной 2048 байт")
		for invite in (wrong, "", first.replace("https://", "http://"), first + "?q=private",
				first + "#private", first.replace(".ru/", ".ru.invalid/").replace(".com/", ".com.invalid/"),
				first + "', auth: ${LITERAL}", limit + "a"):
			if (accepts(binary, root, {**inputs, "TURN_MEETING_LINK": invite}, "-c", path)
					or accepts(binary, root, {**listener_env, "TURN_MEETING_LINK": invite})):
				raise RuntimeError(f"check принял неверное приглашение {provider}")
	for protocol in ("http", "https", "socks5", "vless"):
		for transport in ("udp", "tcp", "tls"):
			case = f"{protocol}/{transport}"
			turn = {**relay, "transport": transport, "ip": "192.0.2.6"}
			if transport == "tls":
				turn["caFile"] = env["TLS_CERT"]
			upstream = {"type": protocol, "address": "server.test:1080", "turnRelay": turn}
			if protocol == "vless":
				upstream["uuid"] = env["VLESS_UUID"]
			config = {"socks": {"listen": "127.0.0.1:1080", "udp": protocol == "socks5"}, "upstreams": [upstream]}
			probe(case, config, True)
			upstream["httpsRelay"] = {"address": "edge.test:443"}
			probe(case + "/httpsRelay", config, False)


def check(binary, root, env, path, validator):
	mode = "yaml"
	try:
		text = path.read_text()
		# В каждую проверку передаём только переменные примера, без ключей другой стороны.
		inputs = {name: env[name] for name in VARIABLE.findall(text)}
		if path.stem == "multi-mixed":
			inputs["PROXY_PASSWORD"] = "mock-proxy,'}: value # ${LITERAL}"
		if not accepts(binary, root, inputs, "-c", path):
			raise ValueError
		expected = expand(yaml.safe_load(text), inputs)
		verify_schema(validator, expected)
		shell_env = {"HOME": env["HOME"], "PATH": env["PATH"], **inputs}
		for mode in ("sh", "bash", "compose"):
			values = read_env(root, shell_env, path.with_suffix(".env"), mode)
			if not accepts(binary, root, values):
				raise ValueError
			if json.dumps(decode(values), sort_keys=True) != json.dumps(expected, sort_keys=True):
				print(f"{path.stem}: {mode} differs from YAML", file=sys.stderr)
				return False
		# Строка с нераскрытым паролем тоже прошла бы проверку на непустое значение.
		for name in PASSTHROUGH.get(path.stem, []):
			mode = f"without {name}"
			if accepts(binary, root, {k: v for k, v in values.items() if k != name}):
				raise ValueError
	except (OSError, ValueError, TypeError, KeyError, AttributeError, yaml.YAMLError,
			subprocess.SubprocessError) as error:
		# В stderr дочерней команды и сообщениях парсера могут быть пароли.
		print(f"{path.stem}: {mode} failed ({type(error).__name__})", file=sys.stderr)
		return False
	return True


def check_values(binary, root, env, validator):
	path = EXAMPLES.parent / "values.yaml"
	mode = "base"
	try:
		run(root, {}, binary, "check", "-c", path)
		verify_schema(validator, yaml.safe_load(path.read_text()))
		# Один префикс «# » отмечает совместимые блоки. Пояснения и альтернативы остаются комментариями.
		mode = "expanded"
		full = root / path.name
		text = re.sub(r"^# ", "", path.read_text(), flags=re.MULTILINE)
		full.write_text(text)
		inputs = {name: env[name] for name in VARIABLE.findall(json.dumps(yaml.safe_load(text)))}
		run(root, inputs, binary, "check", "-c", full)
		verify_schema(validator, expand(yaml.safe_load(text), inputs))
	except (OSError, ValueError, TypeError, KeyError, yaml.YAMLError, subprocess.SubprocessError) as error:
		print(f"{path.name}: {mode} failed ({type(error).__name__})", file=sys.stderr)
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
		env = fixtures(root, binary)
		validator = schema_for(binary, root)
		check_turn(binary, root, env, validator)
		values = check_values(binary, root, env, validator)
		failures = sum(not check(binary, root, env, path, validator) for path in paths)
	print("values.yaml (base, expanded):", "OK" if values else "failed")
	print(f"Configuration pairs: {len(paths)}, failed: {failures} (YAML, sh, bash, Compose)")
	return int(not values or failures != 0)


if __name__ == "__main__":
	sys.exit(main())
