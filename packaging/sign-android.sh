#!/usr/bin/env bash
set -euo pipefail
umask 077
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
# В контейнере ключ доступен только на этапе подписи. Значения из файла не исполняются.
store="$dir/key"
if [[ -n ${2:-} ]]; then
	local_store="$(dirname "$2")/retriever.p12"
	if [[ -f $local_store ]]; then
		[[ -f $2 ]] || { echo "Для retriever.p12 нужен android.env" >&2; exit 1; }
		store=$local_store
	fi
fi
if [[ -n ${2:-} && -f $2 ]]; then
	while IFS= read -r line || [[ -n $line ]]; do
		line=${line%$'\r'}
		case "$line" in
			''|'#'*) continue ;;
			ANDROID_KEYSTORE_BASE64=*|ANDROID_KEYSTORE_PASSWORD=*|ANDROID_KEY_ALIAS=*|ANDROID_KEY_PASSWORD=*) export "${line?}" ;;
			*) echo "Неизвестный параметр подписи Android" >&2; exit 1 ;;
		esac
	done < "$2"
	signing=permanent
elif [[ -n "${ANDROID_KEYSTORE_BASE64:-}${ANDROID_KEYSTORE_PASSWORD:-}${ANDROID_KEY_ALIAS:-}${ANDROID_KEY_PASSWORD:-}" ]]; then
	signing=permanent
else
	signing=temporary
fi

if [[ $signing == temporary ]]; then
	echo "::warning::Временная подпись APK. Следующая сборка потребует переустановки с потерей локальных профилей."
	ANDROID_KEY_ALIAS=retriever
	ANDROID_KEYSTORE_PASSWORD=$(openssl rand -hex 32)
	ANDROID_KEY_PASSWORD=$ANDROID_KEYSTORE_PASSWORD
	export ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_PASSWORD
	keytool -genkeypair -keystore "$store" -storetype PKCS12 -storepass:env ANDROID_KEYSTORE_PASSWORD \
		-alias "$ANDROID_KEY_ALIAS" -keyalg RSA -keysize 3072 -validity 10000 -dname "CN=Retriever temporary"
else
	: "${ANDROID_KEYSTORE_PASSWORD:?}" "${ANDROID_KEY_ALIAS:?}" "${ANDROID_KEY_PASSWORD:?}"
	if [[ $store == "$dir/key" ]]; then
		: "${ANDROID_KEYSTORE_BASE64:?Нет retriever.p12 или ANDROID_KEYSTORE_BASE64}"
		printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 --decode > "$store"
		unset ANDROID_KEYSTORE_BASE64
	elif [[ -n ${ANDROID_KEYSTORE_BASE64:-} ]]; then
		echo "Одновременно заданы retriever.p12 и ANDROID_KEYSTORE_BASE64" >&2
		exit 1
	fi
fi
apk=${1:?}
apksigner sign --ks "$store" --ks-key-alias "$ANDROID_KEY_ALIAS" \
	--ks-pass env:ANDROID_KEYSTORE_PASSWORD --key-pass env:ANDROID_KEY_PASSWORD \
	--v4-signing-enabled false --out "$apk" android/build/outputs/apk/release/retriever-release-unsigned.apk
unset ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_PASSWORD
apksigner verify --verbose --print-certs "$apk"
zipalign -c -P 16 4 "$apk"
if [[ -n ${GITHUB_OUTPUT:-} ]]; then
	echo "signing=$signing" >> "$GITHUB_OUTPUT"
fi
