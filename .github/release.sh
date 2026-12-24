#!/usr/bin/env bash
set -euo pipefail

build_macos=${BUILD_MACOS:-false}
if [[ $build_macos != true && $build_macos != false ]]; then
	echo 'BUILD_MACOS должен быть true или false' >&2
	exit 1
fi

if [[ ${1:-} == --desktop-matrix ]]; then
	jq -cn --argjson macos "$build_macos" '[
		{os:"linux",   arch:"amd64", runner:"ubuntu-24.04"},
		{os:"linux",   arch:"arm64", runner:"ubuntu-24.04-arm"},
		{os:"windows", arch:"amd64", runner:"windows-2025"},
		{os:"macos",   arch:"amd64", runner:"macos-15-intel"},
		{os:"macos",   arch:"arm64", runner:"macos-15"}
	] | {include: map(select(.os != "macos" or $macos))}'
	exit 0
fi

multilingual_notes=${MULTILINGUAL_NOTES:-false}
if [[ $multilingual_notes != true && $multilingual_notes != false ]]; then
	echo 'MULTILINGUAL_NOTES должен быть true или false' >&2
	exit 1
fi

if [[ ${1:-} == --dispatch ]]; then
	[[ ${GITHUB_EVENT_NAME:?} == workflow_dispatch && ${GITHUB_REF_TYPE:?} == branch ]]
	# Проверяем обе версии до создания тега, пока ошибку можно исправить новым коммитом.
	tag=$(python3 - <<'PYTHON'
import tomllib

def version(file):
	with open(file, "rb") as f:
		return tomllib.load(f)["package"]["version"]

server = version("Cargo.toml")
if version("desktop/Cargo.toml") != server:
	raise SystemExit("Версии сервера и Desktop должны совпадать")
print(f"v{server}")
PYTHON
	)
else
	tag=${GITHUB_REF_NAME:?}
fi
if [[ ! $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
	echo 'Ожидается стабильная версия X.Y.Z в Cargo.toml и тег vX.Y.Z' >&2
	exit 1
fi
version=${tag#v}
image="ghcr.io/${GITHUB_REPOSITORY,,}"
export GH_REPO="$GITHUB_REPOSITORY"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

python3 - "$version" "$multilingual_notes" > "$tmp/notes" <<'PYTHON'
import os
import re
import sys
from pathlib import Path

version, multilingual = sys.argv[1:]
warnings = {
	"CHANGELOG.md": "APK подписан временным ключом. Установка следующей сборки поверх этой версии невозможна. При удалении приложения теряются локальные профили.",
	"CHANGELOG.en.md": "This APK uses a temporary signing key. The next build cannot be installed as an update. Uninstalling the app deletes local profiles.",
	"CHANGELOG.zh-CN.md": "此 APK 使用临时密钥签名。下一个版本无法覆盖安装。卸载应用会删除本地配置。",
}

def section(file):
	path = Path(file)
	if not path.is_file():
		raise SystemExit(f"Нет файла {file}")
	lines = path.read_text(encoding="utf-8").splitlines()
	starts = [i + 1 for i, line in enumerate(lines) if line == f"## {version}"]
	if len(starts) == 1:
		start = starts[0]
		end = next((i for i in range(start, len(lines)) if lines[i].startswith("## ")), len(lines))
		body = "\n".join(lines[start:end])
		if body.strip():
			if os.environ.get("ANDROID_SIGNING") == "temporary":
				return f"> **Android** — {warnings[file]}\n\n{body}"
			return body
	raise SystemExit(f"Нет единственной непустой секции {file} для {version}")

if multilingual == "true":
	base = f"{os.environ['GITHUB_SERVER_URL']}/{os.environ['GH_REPO']}/blob/v{version}/"
	for lang, file in [("Русский", "CHANGELOG.md"), ("English", "CHANGELOG.en.md"), ("简体中文", "CHANGELOG.zh-CN.md")]:
		body = section(file).strip()
		print(f"## [{lang}]({base}{file}#{version.replace('.', '')})\n")
		print(re.sub(r"\]\((?=[\w.-]+/)", lambda _: "](" + base, body))
		print()
else:
	print(section("CHANGELOG.md"))
PYTHON

if [[ ${1:-} == --dispatch ]]; then
	ref="refs/tags/$tag"
	if git show-ref --verify --quiet "refs/remotes/origin/$tag"; then
		echo "Имя $tag уже занято веткой. Для запуска по тегу нужно однозначное имя." >&2
		exit 1
	fi
	if git show-ref --verify --quiet "$ref"; then
		commit=$(git rev-parse --verify "$ref^{commit}")
		if [[ $commit != "$GITHUB_SHA" ]]; then
			echo "Тег $tag уже указывает на $commit. Для нового коммита обновите Cargo.toml и CHANGELOG.md." >&2
			exit 1
		fi
		echo "Повторный запуск для $tag ($commit)"
	else
		gh api --method POST "repos/$GH_REPO/git/refs" -f ref="$ref" -f sha="$GITHUB_SHA" --silent
		echo "Создан $tag для $GITHUB_SHA"
	fi

	# Создание тега с GITHUB_TOKEN не вызывает push-workflow. Для Cosign нужен запуск именно на теге.
	url=$(gh api --method POST "repos/$GH_REPO/actions/workflows/build.yml/dispatches" \
		-H 'X-GitHub-Api-Version: 2026-03-10' -f ref="$tag" -F "inputs[build_macos]=$build_macos" \
		-F "inputs[multilingual_notes]=$multilingual_notes" --jq '.html_url')
	[[ $url == "$GITHUB_SERVER_URL/$GH_REPO/actions/runs/"* ]]
	printf 'Сборка и публикация %s — %s\n' "$tag" "$url"
	printf 'Запущена [сборка и публикация %s](%s) для коммита %s. Сборка macOS — %s. Описание на трёх языках — %s.\n' "$tag" "$url" "$GITHUB_SHA" "$build_macos" "$multilingual_notes" >> "$GITHUB_STEP_SUMMARY"
	exit 0
fi

# Ошибку API нельзя принимать за отсутствие выпуска.
gh api --paginate "repos/$GH_REPO/releases?per_page=100" | jq -s 'add // []' > "$tmp/releases"
stable=$(jq -r '.[] | select(.draft == false and .prerelease == false) | .tag_name | select(test("^v[0-9]+[.][0-9]+[.][0-9]+$"))' "$tmp/releases")
latest=false
if [[ $(printf '%s\n' "$stable" "$tag" | LC_ALL=C sort -V | tail -n 1) == "$tag" ]]; then
	latest=true
fi

jq -e --arg tag "$tag" '[.[] | select(.tag_name == $tag)] | if length > 1 then error("ambiguous release") else .[0] // {} end' "$tmp/releases" > "$tmp/existing"
state=new
macos_marker="<!-- retriever macos=$build_macos -->"
if jq -e 'has("tag_name")' "$tmp/existing" >/dev/null; then
	# Не публикуем чужой черновик и не переписываем подписанные файлы готового выпуска.
	if ! jq -e --arg marker "<!-- retriever $GITHUB_SHA -->" '(.body // "" | split("\n") | map(rtrimstr("\r")) | index($marker)) != null and .prerelease == false' "$tmp/existing" >/dev/null; then
		echo "Релиз $tag уже существует без отметки этой сборки" >&2
		exit 1
	fi
	state=$(jq -r 'if .draft then "draft" else "published" end' "$tmp/existing")
	# --clobber заменяет одноимённые файлы, но не удаляет DMG от предыдущей попытки.
	if [[ $state == draft ]] && ! jq -e --arg marker "$macos_marker" '(.body | split("\n") | map(rtrimstr("\r")) | index($marker)) != null' "$tmp/existing" >/dev/null; then
		echo "Для завершения черновика $tag повторите запуск с прежним значением build_macos" >&2
		exit 1
	fi
fi
printf '\n<!-- retriever %s -->\n%s\n' "$GITHUB_SHA" "$macos_marker" >> "$tmp/notes"

desktop=(
	retriever-desktop-windows-amd64.msi
	retriever-desktop-windows-amd64-portable.exe
	retriever-desktop-linux-{amd64,arm64}.{deb,rpm,AppImage}
)
if [[ $build_macos == true ]]; then
	desktop+=(retriever-desktop-macos-{amd64,arm64}.dmg)
fi
apk=retriever-android.apk
packages=("${desktop[@]/#/desktop-dist/}" "android-dist/$apk")
if [[ $state != published ]]; then
	# Неполная сборка не должна создавать образ или черновик релиза.
	if [[ ${ANDROID_SIGNING:-} != permanent && ${ANDROID_SIGNING:-} != temporary ]]; then
		echo 'Неизвестный тип подписи Android APK' >&2
		exit 1
	fi
	for asset in "${packages[@]}"; do
		[[ -f $asset && -s $asset && ! -L $asset ]] || {
			echo "Отсутствует пакет $asset" >&2
			exit 1
		}
	done
fi
echo "$GH_TOKEN" | docker login ghcr.io -u "$GITHUB_ACTOR" --password-stdin
if [[ $state == published ]]; then
	# При сбое после публикации восстанавливаем только latest по проверенному digest.
	[[ $latest == true ]] || exit 0
	digest=$(docker buildx imagetools inspect "$image:$version" --format '{{.Manifest.Digest}}')
	[[ $digest =~ ^sha256:[0-9a-f]{64}$ ]]
	cosign verify --certificate-identity "$GITHUB_SERVER_URL/$GH_REPO/.github/workflows/build.yml@refs/tags/$tag" \
		--certificate-oidc-issuer https://token.actions.githubusercontent.com "$image@$digest" >/dev/null
else
	cp install.sh LICENSE dist/
	docker buildx build --platform linux/amd64,linux/arm64 \
		--file .github/release.Dockerfile \
		--label "org.opencontainers.image.source=$GITHUB_SERVER_URL/$GITHUB_REPOSITORY" \
		--label "org.opencontainers.image.revision=$GITHUB_SHA" \
		--metadata-file "$tmp/image.json" \
		--tag "$image:$version" --push dist
	digest=$(jq -er '."containerimage.digest"' "$tmp/image.json")
	[[ $digest =~ ^sha256:[0-9a-f]{64}$ ]]
	cosign sign --yes "$image@$digest"

	# Считаем только сжатые слои linux/amd64. В индекс также входят arm64 и аттестации.
	amd64=$(docker buildx imagetools inspect "$image@$digest" --raw |
		jq -er '.manifests[] | select(.platform.os=="linux" and .platform.architecture=="amd64") | .digest')
	docker buildx imagetools inspect "$image@$amd64" --raw |
		jq -e '([.layers[].size] | add | select(. > 0)) as $size |
		{schemaVersion:1, label:"image amd64", message:((($size / 1048576 * 10 | round) / 10 | tostring) + " MiB"), color:"blue"}' > dist/image-size.json

	# В контекст сборки образа попадают только серверные бинарники.
	cp THIRD_PARTY_NOTICES "${packages[@]}" dist/
	signed=(retriever-linux-amd64 retriever-linux-arm64 install.sh "${desktop[@]}" "$apk")
	files=("${signed[@]}" LICENSE THIRD_PARTY_NOTICES image-size.json)
	(
		cd dist
		sha256sum "${files[@]}" > SHA256SUMS
		for asset in "${signed[@]}" SHA256SUMS; do
			cosign sign-blob --yes --bundle "$asset.sigstore.json" "$asset"
		done
	)
	if [[ $state == new ]]; then
		gh release create "$tag" --verify-tag --draft --title "$tag" --notes-file "$tmp/notes"
	fi
	upload=("${files[@]}" SHA256SUMS "${signed[@]/%/.sigstore.json}" SHA256SUMS.sigstore.json)
	gh release upload "$tag" --clobber "${upload[@]/#/dist/}"
	gh release edit "$tag" --draft=false --latest="$latest" --notes-file "$tmp/notes"
fi
if [[ $latest == true ]]; then
	docker buildx imagetools create --tag "$image:latest" "$image@$digest"
fi
