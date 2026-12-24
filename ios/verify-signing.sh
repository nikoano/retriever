#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 || ! -d $1 ]]; then
	echo "bash ios/verify-signing.sh /path/to/Retriever.xcarchive/Products/Applications/Retriever.app" >&2
	exit 2
fi

python3 - "$1" <<'PYTHON'
import datetime
import plistlib
import subprocess
import sys
import tempfile
from pathlib import Path
from xml.parsers.expat import ExpatError

app = Path(sys.argv[1]).resolve()
tunnel = app / "PlugIns/RetrieverTunnel.appex"
network = "com.apple.developer.networking.networkextension"
groups = "keychain-access-groups"

def require(ok, message):
	if not ok:
		sys.exit(f"{bundle.name} — {message}")

def permitted(value, patterns):
	return "*" not in value and any(p == value or (p.endswith("*") and value.startswith(p[:-1])) for p in patterns)

def check():
	require(bundle.is_dir(), "в архиве нет расширения VPN")
	subprocess.run(["codesign", "--verify", "--strict", "--deep", "-R=anchor apple generic", bundle], check=True)
	signed = plistlib.loads(subprocess.check_output(["codesign", "--display", "--entitlements", "-", "--xml", bundle]))
	profile = plistlib.loads(subprocess.check_output(["security", "cms", "-D", "-i", bundle / "embedded.mobileprovision"]))
	with tempfile.TemporaryDirectory() as work:
		subprocess.run(["codesign", "--display", "--extract-certificates", bundle], cwd=work, check=True)
		certificate = (Path(work) / "codesign0").read_bytes()
	require(certificate in profile["DeveloperCertificates"], "сертификата подписи нет в профиле")
	now = datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)
	require(profile["ExpirationDate"] > now, "срок действия профиля истёк")
	info = plistlib.loads((bundle / "Info.plist").read_bytes())
	allowed = profile["Entitlements"]
	team = signed["com.apple.developer.team-identifier"]
	require(team in profile["TeamIdentifier"] and allowed.get("com.apple.developer.team-identifier", team) == team,
		"не совпадает команда разработчиков")
	identifier = signed["application-identifier"]
	prefix = identifier.split(".", 1)[0]
	require(prefix in profile["ApplicationIdentifierPrefix"] and identifier == prefix + "." + info["CFBundleIdentifier"]
		and permitted(identifier, [allowed["application-identifier"]]), "проверьте App ID и профиль")
	require(all(isinstance(e.get(network), list) and "packet-tunnel-provider" in e[network] for e in [allowed, signed]),
		"нет разрешения Packet Tunnel")
	shared = info["RetrieverKeychainGroup"]
	require(signed[groups][:2] == [identifier, shared] and set(signed[groups][2:]) <= {"com.apple.token"}
		and all(permitted(group, allowed[groups]) for group in signed[groups]),
		"проверьте группы доступа к Связке ключей")
	return info, team, identifier, certificate

try:
	bundle = app
	main, team, identifier, certificate = check()
	require(main["RetrieverKeychainGroup"] == identifier + ".vpn", "неверная группа VPN")
	bundle = tunnel
	extension, provider_team, provider_id, provider_certificate = check()
	require(provider_team == team and provider_certificate == certificate, "нужна та же подпись, что и у приложения")
	require(provider_id == identifier + ".tunnel", "неверный App ID расширения")
	require(all(main[key] == extension[key] for key in ["RetrieverKeychainGroup", "CFBundleVersion", "CFBundleShortVersionString"]),
		"версия или группа VPN отличается от приложения")
	entry = extension["NSExtension"]
	require(entry["NSExtensionPointIdentifier"] == "com.apple.networkextension.packet-tunnel" and
		entry["NSExtensionPrincipalClass"] == "RetrieverTunnel.PacketTunnelProvider", "неверная точка входа VPN")
except subprocess.CalledProcessError as error:
	sys.exit(f"{bundle.name} — проверка {error.cmd[0]} завершилась с ошибкой")
except (KeyError, OSError, TypeError, ValueError, plistlib.InvalidFileException, ExpatError) as error:
	sys.exit(f"{bundle.name} — не удалось прочитать данные подписи или профиля ({error})")
print("Подписи и профили приложения и расширения VPN согласованы.")
PYTHON
