#!/usr/bin/env bash
set -euo pipefail

if [[ ${1:-} == --dispatch ]]; then
	[[ ${GITHUB_EVENT_NAME:?} == workflow_dispatch && ${GITHUB_REF_TYPE:?} == branch ]]
	tag=v$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["package"]["version"])')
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

awk -v heading="## $version" '
	/^## / { selected = ($0 == heading); if (selected) count++; next }
	selected { print; if (NF) content = 1 }
	END { if (count != 1 || !content) exit 1 }
' CHANGELOG.md > "$tmp/notes" || { echo "Нет единственной непустой секции CHANGELOG.md для $version" >&2; exit 1; }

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
		-H 'X-GitHub-Api-Version: 2026-03-10' -f ref="$tag" --jq '.html_url')
	[[ $url == "$GITHUB_SERVER_URL/$GH_REPO/actions/runs/"* ]]
	printf 'Сборка и публикация %s — %s\n' "$tag" "$url"
	printf 'Запущена [сборка и публикация %s](%s) для коммита %s.\n' "$tag" "$url" "$GITHUB_SHA" >> "$GITHUB_STEP_SUMMARY"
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
if jq -e 'has("tag_name")' "$tmp/existing" >/dev/null; then
	# Не публикуем чужой черновик и не переписываем подписанные файлы готового выпуска.
	if ! jq -e --arg marker "<!-- retriever $GITHUB_SHA -->" '(.body // "" | split("\n") | map(rtrimstr("\r")) | index($marker)) != null and .prerelease == false' "$tmp/existing" >/dev/null; then
		echo "Релиз $tag уже существует без отметки этой сборки" >&2
		exit 1
	fi
	state=$(jq -r 'if .draft then "draft" else "published" end' "$tmp/existing")
fi
printf '\n<!-- retriever %s -->\n' "$GITHUB_SHA" >> "$tmp/notes"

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

	(
		cd dist
		sha256sum retriever-linux-amd64 retriever-linux-arm64 install.sh LICENSE image-size.json > SHA256SUMS
		for asset in retriever-linux-amd64 retriever-linux-arm64 install.sh SHA256SUMS; do
			cosign sign-blob --yes --bundle "$asset.sigstore.json" "$asset"
		done
	)
	if [[ $state == new ]]; then
		gh release create "$tag" --verify-tag --draft --title "$tag" --notes-file "$tmp/notes"
	fi
	gh release upload "$tag" --clobber dist/retriever-linux-amd64 dist/retriever-linux-arm64 \
		dist/install.sh dist/SHA256SUMS dist/LICENSE dist/image-size.json dist/*.sigstore.json
	gh release edit "$tag" --draft=false --latest="$latest" --notes-file "$tmp/notes"
fi
if [[ $latest == true ]]; then
	docker buildx imagetools create --tag "$image:latest" "$image@$digest"
fi
