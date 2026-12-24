#!/usr/bin/env bash
# Требуются стандартные утилиты macOS, инструменты разработчика Apple и Python 3.11+.
set -euo pipefail
binary=${1:?путь к бинарнику}
arch=${2:?amd64 или arm64}
mkdir -p "${3:?каталог пакетов}"
case "$arch" in
	amd64) cpu=x86_64 ;;
	arm64) cpu=arm64 ;;
	*) exit 1 ;;
esac
lipo "$binary" -verify_arch "$cpu"
version=$(python3 -c 'import tomllib; print(tomllib.load(open("desktop/Cargo.toml","rb"))["package"]["version"])')
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
bundle="$tmp/image/Retriever.app"
mkdir -p "$bundle/Contents/"{MacOS,Resources} "$tmp/Retriever.iconset"
install -m 755 "$binary" "$bundle/Contents/MacOS/retriever-desktop"
cp LICENSE THIRD_PARTY_NOTICES "$bundle/Contents/Resources/"
for n in 16 32 128 256 512; do
	for scale in 1 2; do
		suffix=
		if [[ $scale == 2 ]]; then suffix=@2x; fi
		side=$((n * scale))
		sips -z "$side" "$side" desktop/assets/retriever.png --out "$tmp/Retriever.iconset/icon_${n}x${n}${suffix}.png" >/dev/null
	done
done
iconutil -c icns "$tmp/Retriever.iconset" -o "$bundle/Contents/Resources/Retriever.icns"
cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Retriever</string>
  <key>CFBundleDisplayName</key><string>Retriever Desktop</string>
  <key>CFBundleIdentifier</key><string>io.github.nikoano.retriever</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>retriever-desktop</string>
  <key>CFBundleIconFile</key><string>Retriever</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$bundle/Contents/Info.plist"
if [[ -n ${RETRIEVER_MAC_IDENTITY:-}${RETRIEVER_MAC_PROFILE:-}${RETRIEVER_TUNNEL_PROFILE:-}${RETRIEVER_TUNNEL_BINARY:-} ]]; then
	identity=${RETRIEVER_MAC_IDENTITY:?нужен Developer ID Application}
	provider=${RETRIEVER_TUNNEL_BINARY:?нужен retriever-packet-tunnel}
	lipo "$provider" -verify_arch "$cpu"
	extension="$bundle/Contents/Library/SystemExtensions/io.github.nikoano.retriever.tunnel.systemextension"
	mkdir -p "$extension/Contents/MacOS"
	install -m 755 "$provider" "$extension/Contents/MacOS/retriever-packet-tunnel"
	install -m 644 "${RETRIEVER_MAC_PROFILE:?нужен профиль приложения}" "$bundle/Contents/embedded.provisionprofile"
	install -m 644 "${RETRIEVER_TUNNEL_PROFILE:?нужен профиль расширения}" "$extension/Contents/embedded.provisionprofile"
	security cms -D -i "$bundle/Contents/embedded.provisionprofile" -o "$tmp/app.plist"
	security cms -D -i "$extension/Contents/embedded.provisionprofile" -o "$tmp/extension.plist"
	python3 - "$tmp" "$bundle" "$extension" <<'PYTHON'
import datetime, plistlib, sys
from pathlib import Path

tmp, app, extension = map(Path, sys.argv[1:])

def read(path):
	return plistlib.loads(path.read_bytes())

def write(path, data):
	path.write_bytes(plistlib.dumps(data))

info = read(app / "Contents/Info.plist")
identifier = info["CFBundleIdentifier"]
team = read(tmp / "app.plist")["TeamIdentifier"][0]
group = team + "." + identifier
network = "com.apple.developer.networking.networkextension"
install = "com.apple.developer.system-extension.install"
kind = "packet-tunnel-provider-systemextension"

for name, bundle_id in [("app", identifier), ("extension", identifier + ".tunnel")]:
	profile = read(tmp / (name + ".plist"))
	permitted = profile["Entitlements"]
	application_id = team + "." + bundle_id
	if (team not in profile["TeamIdentifier"] or profile["ExpirationDate"] <= datetime.datetime.now(datetime.UTC).replace(tzinfo=None)
			or permitted.get("com.apple.application-identifier") != application_id
			or kind not in permitted.get(network, [])
			or (name == "app" and not permitted.get(install))):
		sys.exit("Не подходит профиль подписи " + bundle_id)
	entitlements = {
		"com.apple.application-identifier": application_id,
		"com.apple.developer.team-identifier": team,
		"com.apple.security.application-groups": [group],
		network: [kind],
	}
	if name == "app":
		entitlements[install] = True
	else:
		entitlements["com.apple.security.app-sandbox"] = True
		entitlements["com.apple.security.network.client"] = True
	write(tmp / (name + ".entitlements"), entitlements)

info["NSSystemExtensionUsageDescription"] = "Расширение Retriever направляет трафик через выбранный сервер VPN."
info["LSMinimumSystemVersion"] = "12.0"
write(app / "Contents/Info.plist", info)
write(extension / "Contents/Info.plist", {
	"CFBundleIdentifier": identifier + ".tunnel",
	"CFBundleExecutable": "retriever-packet-tunnel",
	"CFBundleName": "Retriever VPN",
	"CFBundlePackageType": "SYSX",
	"CFBundleVersion": info["CFBundleVersion"],
	"CFBundleShortVersionString": info["CFBundleShortVersionString"],
	"LSMinimumSystemVersion": info["LSMinimumSystemVersion"],
	"NSSystemExtensionUsageDescription": info["NSSystemExtensionUsageDescription"],
	"NetworkExtension": {
		"NEMachServiceName": group + ".service",
		"NEProviderClasses": {"com.apple.networkextension.packet-tunnel": "RetrieverPacketProvider"},
	},
})
PYTHON
	plutil -lint "$bundle/Contents/Info.plist" "$extension/Contents/Info.plist"
	codesign --force --timestamp --options runtime --sign "$identity" --entitlements "$tmp/extension.entitlements" "$extension"
	codesign --force --timestamp --options runtime --sign "$identity" --entitlements "$tmp/app.entitlements" "$bundle"
	codesign --verify --strict --deep "$bundle"
else
	codesign --force --sign - "$bundle"
	codesign --verify --strict "$bundle"
fi
ln -s /Applications "$tmp/image/Applications"
hdiutil create -ov -format UDZO -volname 'Retriever Desktop' -srcfolder "$tmp/image" "$3/retriever-desktop-macos-$arch.dmg"
