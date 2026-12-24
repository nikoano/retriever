#!/bin/sh
set -eu

renderer=$(cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-gnu |
	python3 -c 'import json, pathlib, sys
package, = (p for p in json.load(sys.stdin)["packages"] if p["name"] == "gpui_renderer_d3d11")
print(pathlib.Path(package["manifest_path"]).parent / "src/shaders.hlsl")')
cd "$GPUI_SHADERS_DIR"
cp "$renderer" shaders.hlsl
export WINEDEBUG=-all WINEDLLOVERRIDES='d3dcompiler_47=n;mscoree,mshtml='
export WINEPREFIX=/tmp/retriever-wine
mkdir -p "$WINEPREFIX"
wineserver64 -p60
trap 'wineserver64 -k || true' EXIT

# GPUI встраивает эти шейдеры в Windows-клиент при сборке release.
for module in quad opaque_quad shadow path_tile underline monochrome_sprite subpixel_sprite polychrome_sprite; do
	for stage in vertex fragment; do
		if [ "$stage" = vertex ]; then profile="vs"; else profile="ps"; fi
		out="${module}_$profile.cso"
		wine64 ./fxc.exe /nologo /T "${profile}_4_1" /E "${module}_$stage" /Fo "$out" /O3 shaders.hlsl
		test -s "$out"
	done
done
