#!/usr/bin/env python3
"""Проверка образа с настройками из Compose и Kubernetes без обращения к кластеру."""

import argparse
import base64
import http.client
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
import time

import yaml

from config_examples import decode, expand


EXAMPLES = Path(__file__).resolve().parents[1] / "examples"
PASSWORD = "test-mirror-password"
CONFIG = "/etc/retriever/config.yaml"
EXAMPLE_IMAGE = "ghcr.io/nikoano/retriever:latest"


def docker(*args, **kwargs):
	return subprocess.check_output(["docker", *args], text=True, timeout=30, **kwargs).strip()


def probe(port, tls, auth):
	if tls:
		# Docker публикует порт на loopback. Для SNI и Host используется имя из mirror.publicUrl.
		host = "mirror.example.com"
		client = http.client.HTTPSConnection(host, context=tls, timeout=3)
		client.sock = tls.wrap_socket(socket.create_connection(("127.0.0.1", port), timeout=3), server_hostname=host)
	else:
		client = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
	try:
		headers = {}
		if auth:
			token = base64.b64encode(f"reader:{PASSWORD}".encode()).decode()
			headers["Authorization"] = "Basic " + token
		client.request("GET", "/v2/", headers=headers)
		reply = client.getresponse()
		if auth:
			assert reply.status == 200 and reply.read() == b"{}", reply.status
		else:
			assert reply.status == 401, reply.status
	finally:
		client.close()


def smoke(image, command, env, mounts, port, tls=None, health=None):
	assert command[0] == "run"
	flags = ["--pull=never", "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
		"-p", f"127.0.0.1::{port}"]
	for name, value in env.items():
		flags.extend(["-e", f"{name}={value}"])
	for dest, path in mounts.items():
		flags.extend(["--mount", f"type=bind,src={path},dst={dest},readonly"])
	container = docker("run", "-d", *flags, image, *command)
	try:
		local = int(docker("port", container, f"{port}/tcp").split(":")[-1])
		deadline = time.monotonic() + 10
		while True:
			try:
				probe(local, tls, False)
				break
			except (OSError, http.client.HTTPException):
				if time.monotonic() >= deadline or docker("inspect", "-f", "{{.State.Running}}", container) != "true":
					raise
				time.sleep(0.2)
		probe(local, tls, True)
		if health:
			assert health[:3] == ["CMD", "/usr/local/bin/retriever", "health"]
			docker("exec", container, *health[1:])
	except Exception:
		subprocess.run(["docker", "logs", "--tail=20", container], timeout=10)
		raise
	finally:
		docker("rm", "-f", container)


def compose(image, path):
	env = dict(os.environ, MIRROR_PASSWORD=PASSWORD, MIRROR_URL="http://127.0.0.1:8080")
	model = docker("compose", "--env-file", "/dev/null", "-f", path, "config", "--format", "json", env=env)
	service = json.loads(model)["services"]["retriever"]
	assert service["image"] == EXAMPLE_IMAGE
	port, = service["ports"]
	assert service["read_only"] and port["host_ip"] == "127.0.0.1"
	assert int(port["published"]) == port["target"] == 8080
	mounts = {}
	if path.name == "compose.yaml":
		volume, = service["volumes"]
		config = EXAMPLES / "configs" / "mirror.yaml"
		assert volume["read_only"] and volume["target"] == CONFIG and volume["source"] == str(config)
		mounts[CONFIG] = config
	else:
		assert not service.get("volumes")
	smoke(image, service["command"], service["environment"], mounts, port["target"],
		health=service["healthcheck"]["test"])


def kubernetes(image, path, root, tls):
	config, deployment, service = yaml.safe_load_all(path.read_text())
	assert [(obj["apiVersion"], obj["kind"]) for obj in (config, deployment, service)] == [
		("v1", "ConfigMap"), ("apps/v1", "Deployment"), ("v1", "Service")]
	pod = deployment["spec"]["template"]
	assert service["spec"]["selector"] == deployment["spec"]["selector"]["matchLabels"] == pod["metadata"]["labels"]
	container, = pod["spec"]["containers"]
	assert container["image"] == EXAMPLE_IMAGE
	port, = container["ports"]
	exposed, = service["spec"]["ports"]
	assert exposed["port"] == 443
	assert exposed["targetPort"] == port["name"] == container["readinessProbe"]["tcpSocket"]["port"]
	secret, = container["env"]
	assert secret["name"] == "RETR_MIRROR__AUTH__PASSWORD"
	assert secret["valueFrom"]["secretKeyRef"] == {"name": "retriever-auth", "key": "password"}
	env = {secret["name"]: PASSWORD}
	volumes = {v["name"]: v for v in pod["spec"]["volumes"]}
	mounts = {}
	for mount in container["volumeMounts"]:
		assert mount["readOnly"]
		volume = volumes[mount["name"]]
		if "secret" in volume:
			assert volume["secret"]["secretName"] == "retriever-tls"
			mounts[mount["mountPath"]] = root / "tls"
		else:
			assert volume["configMap"]["name"] == config["metadata"]["name"]
			(root / "config.yaml").write_text(config["data"]["config.yaml"])
			(root / "config.yaml").chmod(0o644)
			mounts[mount["mountPath"] + "/config.yaml"] = root / "config.yaml"
	if path.name == "kubernetes.yaml":
		source, = container["envFrom"]
		assert source["configMapRef"]["name"] == config["metadata"]["name"]
		assert secret["name"] not in config["data"]
		assert all(isinstance(value, str) for value in config["data"].values())
		env.update(config["data"])
	else:
		assert CONFIG in mounts
	smoke(image, container["args"], env, mounts, port["containerPort"], tls=tls)


SMART = EXAMPLES / "smart-dns"
WORK = "/home/nonroot"
PORTS = {443: 8443, 853: 8853}
DNS_ENV = {"SMART_DNS_DOMAIN": "dns.example.com", "SMART_DNS_IP": "203.0.113.10",
	"SMART_DNS_ALLOW": "198.51.100.0/24"}


def smart_compose(path):
	model = json.loads(docker("compose", "--env-file", "/dev/null", "-f", path,
		"config", "--format", "json", env=dict(os.environ, **DNS_ENV)))
	service = model["services"]["retriever"]
	assert service["image"] == EXAMPLE_IMAGE and service["user"] == "65532:65532"
	assert service["working_dir"] == WORK and service["read_only"]
	assert service["cap_drop"] == ["ALL"] and "no-new-privileges:true" in service["security_opt"]
	ports = service["ports"]
	assert len(ports) == 2 and all(p["protocol"] == "tcp" for p in ports)
	assert {int(p["published"]): p["target"] for p in ports} == PORTS
	volumes = {m["target"]: m for m in service["volumes"]}
	state = volumes.pop(WORK)
	assert state["type"] == "volume" and state["source"] in model["volumes"] and not state.get("read_only")
	config = None
	if path.name == "compose.yaml":
		config = SMART / "config.yaml"
		mount = volumes.pop(CONFIG)
		assert mount["read_only"] and mount["source"] == str(config)
	assert not volumes
	check = service["healthcheck"]["test"]
	assert check[0] == "CMD"
	return service["command"], service["environment"], config, check[1:]


def smart_kubernetes(path, root):
	cm, claim, deployment, service = yaml.safe_load_all(path.read_text())
	assert [item["kind"] for item in (cm, claim, deployment, service)] == [
		"ConfigMap", "PersistentVolumeClaim", "Deployment", "Service"]
	assert claim["spec"]["accessModes"] == ["ReadWriteOnce"]
	assert claim["spec"]["resources"]["requests"]["storage"] == "1Gi"
	spec = deployment["spec"]
	assert spec["replicas"] == 1 and spec["strategy"]["type"] == "Recreate"
	pod = spec["template"]["spec"]
	assert service["spec"]["selector"] == spec["selector"]["matchLabels"] == spec["template"]["metadata"]["labels"]
	assert service["spec"]["type"] == "LoadBalancer" and service["spec"]["externalTrafficPolicy"] == "Local"
	assert pod["securityContext"]["runAsNonRoot"] and not pod["automountServiceAccountToken"]
	assert all(pod["securityContext"][k] == 65532 for k in ("runAsUser", "runAsGroup", "fsGroup"))
	c, = pod["containers"]
	assert c["image"] == EXAMPLE_IMAGE and c["workingDir"] == WORK
	assert c["securityContext"]["readOnlyRootFilesystem"] and not c["securityContext"]["allowPrivilegeEscalation"]
	assert c["securityContext"]["capabilities"]["drop"] == ["ALL"]
	ports = {p["name"]: p["containerPort"] for p in c["ports"]}
	exposed = service["spec"]["ports"]
	assert len(ports) == len(exposed) == 2 and all(p["protocol"] == "TCP" for p in exposed + c["ports"])
	assert {p["port"]: ports[p["targetPort"]] for p in exposed} == PORTS
	mounts = {v["mountPath"]: v for v in c["volumeMounts"]}
	volumes = {v["name"]: v for v in pod["volumes"]}
	state = mounts.pop(WORK)
	assert not state.get("readOnly")
	pvc = volumes[state["name"]]["persistentVolumeClaim"]
	assert pvc["claimName"] == claim["metadata"]["name"] and not pvc.get("readOnly")
	env, config = {}, None
	if path.name == "kubernetes-file.yaml":
		mount = mounts.pop("/etc/retriever")
		assert mount["readOnly"] and volumes[mount["name"]]["configMap"]["name"] == cm["metadata"]["name"]
		config = root / "smart.yaml"
		config.write_text(cm["data"]["config.yaml"])
		config.chmod(0o644)
	else:
		source, = c["envFrom"]
		assert source["configMapRef"]["name"] == cm["metadata"]["name"]
		env = cm["data"]
		assert all(isinstance(v, str) for v in env.values())
	assert not mounts
	return c["args"], env, config, c["readinessProbe"]["exec"]["command"]


def dns_probe(port, tls, dot):
	# A-запрос для встроенного профиля openai обслуживается без внешнего DNS.
	query = bytes.fromhex("123401000001000000000000") + b"\x07chatgpt\x03com\x00\x00\x01\x00\x01"
	domain = DNS_ENV["SMART_DNS_DOMAIN"]
	with socket.create_connection(("127.0.0.1", port), timeout=3) as sock:
		with tls.wrap_socket(sock, server_hostname=domain) as conn:
			if dot:
				conn.sendall(len(query).to_bytes(2, "big") + query)
				with conn.makefile("rb") as f:
					reply = f.read(int.from_bytes(f.read(2), "big"))
			else:
				conn.sendall((f"POST /dns-query HTTP/1.1\r\nHost: {domain}\r\n"
					f"Content-Type: application/dns-message\r\nContent-Length: {len(query)}\r\n"
					"Connection: close\r\n\r\n").encode() + query)
				with http.client.HTTPResponse(conn) as response:
					response.begin()
					assert response.status == 200 and response.getheader("Content-Type") == "application/dns-message"
					reply = response.read()
	assert reply[:2] == query[:2] and reply[2] & 128 and reply[3] & 15 == 0
	assert reply[6:8] == b"\0\1" and reply.endswith(socket.inet_aton(DNS_ENV["SMART_DNS_IP"]))


def smart_smoke(image, path, root, tls):
	print(f"Testing smart-dns/{path.name}", flush=True)
	cmd, env, config, check = smart_compose(path) if path.name.startswith("compose") else smart_kubernetes(path, root)
	assert cmd == (["run", "--config", CONFIG] if config else ["run"])
	assert check == ["/usr/local/bin/retriever", "health", *cmd[1:]]
	settings = expand(yaml.safe_load(config.read_text()), env) if config else decode(env)
	assert settings == expand(yaml.safe_load((SMART / "config.yaml").read_text()), DNS_ENV)
	smart = settings["smartDns"]
	assert smart["tls"] == {"mode": "auto", "directory": "./acme"}
	assert smart["rules"] == {"directory": "./smartdns", "proxy": {"profiles": ["openai", "youtube"]}}
	assert settings["upstreams"] == [{"type": "direct"}]
	assert smart["access"]["allow"] == smart["sni"]["access"]["allow"] == [DNS_ENV["SMART_DNS_ALLOW"]]
	flags = ["--pull=never", "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
		"--workdir", WORK, "--user", "65532:65532"]
	for k, v in env.items():
		flags.extend(["-e", f"{k}={v}"])
	if config:
		flags.extend(["--mount", f"type=bind,src={config},dst={CONFIG},readonly"])
	# Проверяем исходный режим auto. Запуск с временным сертификатом исключает выпуск ACME.
	docker("run", "--rm", "--network=none", *flags, image, "check", *cmd[1:])
	for port in PORTS.values():
		flags.extend(["-p", f"127.0.0.1::{port}/tcp"])
	flags.extend(["--mount", f"type=bind,src={root}/tls,dst=/tls,readonly"])
	gateway = docker("network", "inspect", "bridge", "-f", "{{(index .IPAM.Config 0).Gateway}}")
	# Тестовый кеш проверяет создание каталогов состояния от имени UID 65532 без запуска ACME и GeoIP.
	directory = smart["tls" if config else "rules"]["directory"]
	# Открываем тестовые порты только на loopback. Вместо внешних подключений используем локальный адрес.
	overrides = ["--set", "smartDns.tls={mode: manual, cert: /tls/tls.crt, key: /tls/tls.key}",
		"--set", f"smartDns.access.allow=[127.0.0.1, {gateway}]",
		"--set", "upstreams=[{type: http, address: '127.0.0.1:1'}]",
		"--set", "mirror={listen: '127.0.0.1:8080', publicUrl: 'http://127.0.0.1:8080', auth: {password: fixture}}",
		"--set", f"cache={{enabled: true, directory: {directory}, maxSize: 1MiB}}"]
	volume = docker("volume", "create")
	container = None
	try:
		container = docker("run", "-d", *flags, "-v", f"{volume}:{WORK}", image, *cmd, *overrides)
		ports = {public: int(docker("port", container, f"{internal}/tcp").split(":")[-1])
			for public, internal in PORTS.items()}
		deadline = time.monotonic() + 10
		while True:
			try:
				dns_probe(ports[853], tls, True)
				break
			except OSError:
				if time.monotonic() >= deadline or docker("inspect", "-f", "{{.State.Running}}", container) != "true":
					raise
				time.sleep(0.2)
		dns_probe(ports[443], tls, False)
		docker("exec", container, *check)
		docker("cp", f"{container}:{WORK}/{Path(directory).name}/retriever-v1/.lock", root / "write-check")
	except Exception:
		if container:
			subprocess.run(["docker", "logs", "--tail=20", container], timeout=10)
		raise
	finally:
		if container:
			docker("rm", "-f", container)
		docker("volume", "rm", volume)


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--image", required=True)
	image = parser.parse_args().image
	if not __debug__:
		parser.error("Python assertions must be enabled")
	assert docker("image", "inspect", "-f", "{{.Config.User}}", image).split(":")[0] == "65532"
	for name in ("compose.yaml", "compose-env.yaml"):
		print(f"Testing {name}", flush=True)
		compose(image, EXAMPLES / name)
	with tempfile.TemporaryDirectory(prefix="retriever-deploy-") as directory:
		root = Path(directory)
		keys = root / "tls"
		keys.mkdir()
		subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
			"-subj", "/CN=mirror.example.com", "-addext", "subjectAltName=DNS:mirror.example.com,DNS:dns.example.com",
			"-keyout", "tls.key", "-out", "tls.crt"], cwd=keys, check=True, stderr=subprocess.PIPE)
		# В контейнер монтируется только подкаталог с одноразовыми ключами для UID 65532.
		keys.chmod(0o755)
		for key in keys.iterdir():
			key.chmod(0o644)
		tls = ssl.create_default_context(cafile=str(keys / "tls.crt"))
		for name in ("kubernetes.yaml", "kubernetes-file.yaml"):
			print(f"Testing {name}", flush=True)
			kubernetes(image, EXAMPLES / name, root, tls)
		for name in ("compose.yaml", "compose-env.yaml", "kubernetes.yaml", "kubernetes-file.yaml"):
			smart_smoke(image, SMART / name, root, tls)


if __name__ == "__main__":
	main()
