#!/usr/bin/env bash
set -euo pipefail

cd "$SRCROOT/.."
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
export CARGO_TARGET_DIR="$PROJECT_TEMP_DIR/cargo"
version=$(awk -F '"' '/^version = "/ {print $2; exit}' ios/native/Cargo.toml)
if [[ -z "$version" || $version != "$MARKETING_VERSION" ]]; then
	echo "error: Проверьте версии в ios/Retriever.xcconfig и ios/native/Cargo.toml" >&2
	exit 1
fi

case "$CONFIGURATION" in
	Debug) profile=dev; folder=debug ;;
	Release) profile=release; folder=release ;;
	*) echo "error: Неизвестная конфигурация $CONFIGURATION" >&2; exit 1 ;;
esac

# Иначе SDK устройства попадёт и в сборку инструментов Cargo для самого Mac.
unset SDKROOT CFLAGS CXXFLAGS LDFLAGS
compiler=$(xcrun --sdk "$PLATFORM_NAME" --find clang)
archiver=$(xcrun --sdk "$PLATFORM_NAME" --find ar)
read -r -a arches <<< "$ARCHS"
libraries=()
for arch in "${arches[@]}"; do
	case "$PLATFORM_NAME:$arch" in
		iphoneos:arm64) target=aarch64-apple-ios ;;
		iphonesimulator:arm64) target=aarch64-apple-ios-sim ;;
		iphonesimulator:x86_64) target=x86_64-apple-ios ;;
		*) echo "error: Не поддерживается $PLATFORM_NAME $arch" >&2; exit 1 ;;
	esac
	id=${target//-/_}
	export "CC_$id=$compiler" "AR_$id=$archiver"
	cargo build --locked -p retriever-ios --target "$target" --profile "$profile"
	libraries+=("$CARGO_TARGET_DIR/$target/$folder/libretriever_ios.a")
done

mkdir -p "$BUILT_PRODUCTS_DIR"
if [[ ${#libraries[@]} == 1 ]]; then
	cmp -s "${libraries[0]}" "$SCRIPT_OUTPUT_FILE_0" || cp "${libraries[0]}" "$SCRIPT_OUTPUT_FILE_0"
else
	xcrun lipo -create "${libraries[@]}" -output "$SCRIPT_OUTPUT_FILE_0"
	xcrun lipo "$SCRIPT_OUTPUT_FILE_0" -verify_arch "${arches[@]}"
fi
