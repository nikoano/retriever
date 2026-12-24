#!/usr/bin/env bash
# Сборка из корня репозитория на Linux той же архитектуры, что и бинарник.
set -euo pipefail
binary=$(realpath "${1:?путь к бинарнику}")
arch=${2:?amd64 или arm64}
mkdir -p "${3:?каталог пакетов}"
out=$(realpath "$3")/retriever-desktop-linux-$arch
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
version=$(python3 -c 'import tomllib; print(tomllib.load(open("desktop/Cargo.toml","rb"))["package"]["version"])')
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
[[ $("$binary" --version) == "retriever-desktop $version" ]]

case "$arch-$(uname -m)" in
	amd64-x86_64)
		runtime=x86_64
		runtime_hash=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
		nfpm=x86_64
		nfpm_hash=494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15
		;;
	arm64-aarch64)
		runtime=aarch64
		runtime_hash=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
		nfpm=arm64
		nfpm_hash=c8fbda66464c76d0dff238ac6edbca5d818c14b333a10611f7dd9a492b7cefde
		;;
	*) echo "Сборка требует целевой архитектуры $arch" >&2; exit 1 ;;
esac
fetch_tool() {
	printf 'Загрузка %s\n' "$1" >&2
	curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 --retry-all-errors --connect-timeout 15 --max-time 180 "$1" -o "$tmp/$2"
	echo "$3  $tmp/$2" | sha256sum --strict -c -
}
fetch_tool "https://github.com/goreleaser/nfpm/releases/download/v2.49.2/nfpm_2.49.2_Linux_$nfpm.tar.gz" nfpm.tgz "$nfpm_hash"
fetch_tool "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$runtime" runtime "$runtime_hash"
fetch_tool 'https://raw.githubusercontent.com/AppImage/type2-runtime/20251108/LICENSE' runtime.LICENSE aa154fc9070614bbe7921f89db11efd1dba7a1f3a41685958110e2230f9c0ca1
tar -xzf "$tmp/nfpm.tgz" -C "$tmp" nfpm

app="$tmp/AppDir"
install -Dm755 "$binary" "$app/usr/bin/retriever-desktop"
install -Dm644 desktop/packaging/retriever-desktop.desktop "$app/usr/share/applications/retriever-desktop.desktop"
install -Dm644 desktop/assets/retriever.svg "$app/usr/share/icons/hicolor/scalable/apps/retriever-desktop.svg"
install -Dm644 LICENSE "$app/usr/share/doc/retriever-desktop/LICENSE"
install -Dm644 THIRD_PARTY_NOTICES "$app/usr/share/doc/retriever-desktop/THIRD_PARTY_NOTICES"

# Маркер позволяет GUI передать обновление установленному пакетному менеджеру.
glibc=$(readelf --version-info "$binary" | grep -oE 'GLIBC_[0-9]+\.[0-9]+' | sort -Vu | tail -1)
cd "$tmp"
cat > nfpm.yaml <<YAML
name: retriever-desktop
arch: $arch
platform: linux
version: "$version"
release: 1
maintainer: nikoano <nikoano@users.noreply.github.com>
homepage: https://github.com/nikoano/retriever
license: Apache-2.0
description: Native desktop client for local proxies, DNS, SSH tunnels and artifact mirrors
section: net
overrides:
  deb:
    depends:
      - libc6 (>= ${glibc#GLIBC_})
      - libgcc-s1
      - libxcb1
      - libxkbcommon-x11-0
      - libvulkan1
      - libfontconfig1
      - xdg-utils
  rpm:
    depends:
      - glibc >= ${glibc#GLIBC_}
      - libgcc
      - libxcb.so.1()(64bit)
      - libxkbcommon-x11.so.0()(64bit)
      - libvulkan.so.1()(64bit)
      - libfontconfig.so.1()(64bit)
      - xdg-utils
contents:
  - src: AppDir/usr/bin/retriever-desktop
    dst: /usr/bin/retriever-desktop
    file_info:
      mode: 0755
  - src: AppDir/usr/share/
    dst: /usr/share/
    type: tree
  - src: package
    dst: /usr/share/retriever-desktop/package
    file_info:
      mode: 0644
YAML
for format in deb rpm; do
	echo "$format" > package
	./nfpm package --packager "$format" --target "$out.$format"
done

# В AppImage включаем часто отсутствующие библиотеки XKB. Драйверы Vulkan берём из системы.
sysroot=${RETRIEVER_PACKAGE_SYSROOT:-}
libdir="$sysroot/usr/lib/$runtime-linux-gnu"
for item in libxkbcommon-x11.so.0:libxkbcommon-x11-0 libxkbcommon.so.0:libxkbcommon0 libxcb-xkb.so.1:libxcb-xkb1; do
	lib=${item%:*}
	pkg=${item#*:}
	install -Dm644 "$libdir/$lib" "$app/usr/lib/$lib"
	install -Dm644 "$sysroot/usr/share/doc/$pkg/copyright" "$app/usr/share/doc/$pkg/copyright"
done
cp runtime.LICENSE "$app/usr/share/doc/retriever-desktop/"
cp "$app/usr/share/applications/retriever-desktop.desktop" "$app/"
cp "$app/usr/share/icons/hicolor/scalable/apps/retriever-desktop.svg" "$app/"
ln -s retriever-desktop.svg "$app/.DirIcon"
cat > "$app/AppRun" <<'RUN'
#!/bin/sh
set -eu
export LD_LIBRARY_PATH="$APPDIR/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$APPDIR/usr/bin/retriever-desktop" "$@"
RUN
chmod 755 "$app/AppRun"
mksquashfs "$app" filesystem.squashfs -all-root -noappend -comp zstd -no-progress
cat runtime filesystem.squashfs > "$out.AppImage"
chmod 755 "$out.AppImage"
[[ $("$out.AppImage" --appimage-extract-and-run --version) == "retriever-desktop $version" ]]
