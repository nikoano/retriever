# Запуск в контейнерах

Образ `ghcr.io/nikoano/retriever` содержит один статический бинарник и запускается от непривилегированного пользователя. Для проверки до публикации образа на Linux amd64 нужны Rust, musl-tools, компилятор C и CMake.

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --locked --release --target x86_64-unknown-linux-musl
out=$(mktemp -d)
cp LICENSE "$out/"
cp target/x86_64-unknown-linux-musl/release/retriever "$out/retriever-linux-amd64"
docker buildx build --platform linux/amd64 --load -t retriever:local -f .github/release.Dockerfile "$out"
```

На Linux arm64 подставь `aarch64-unknown-linux-musl` и `arm64`. Для сборки обеих архитектур в GitHub Actions используется отдельный раннер для каждой. По тегу `vX.Y.Z` workflow публикует бинарники и SHA256SUMS в GitHub Releases, а образ с тегами `X.Y.Z` и `latest` в GHCR. При первой публикации проверь видимость пакета в GitHub. Для воспроизводимой установки закрепляй версию образа или digest.

## Docker и Podman

Запускай из корня проекта. Подставь `retriever:local` вместо адреса GHCR, если используешь локальную сборку. Подготовь переменные в Bash.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
export MIRROR_URL=http://127.0.0.1:8080
```

```sh
docker run --rm --read-only -p 127.0.0.1:8080:8080 \
  -e MIRROR_PASSWORD -e MIRROR_URL \
  -v "$PWD/examples/mirror.yaml:/etc/retriever/config.yaml:ro" \
  ghcr.io/nikoano/retriever:latest run -c /etc/retriever/config.yaml
```

```sh
podman run --rm --read-only -p 127.0.0.1:8080:8080 \
  -e MIRROR_PASSWORD -e MIRROR_URL \
  -v "$PWD/examples/mirror.yaml:/etc/retriever/config.yaml:ro" \
  ghcr.io/nikoano/retriever:latest run -c /etc/retriever/config.yaml
```

На хостах с SELinux для отдельного файла настроек может понадобиться `:ro,Z`. Для доступа с других машин заверши TLS на reverse proxy и задай внешний адрес в `MIRROR_URL`. Если TLS или кеш обслуживает сам Retriever, смонтируй отдельный каталог с правом записи для UID 65532.

## Compose

```sh
docker compose -f examples/compose.yaml up -d
curl -fu reader http://127.0.0.1:8080/v2/
```

## Kubernetes

[Пример манифеста](../examples/kubernetes.yaml) создаёт Deployment и ClusterIP Service. В целевом namespace заранее подготовь Secret `retriever-auth` с ключом `password` и TLS Secret `retriever-tls` с ключами `tls.crt` и `tls.key`. Укажи в `RETR_MIRROR__PUBLIC_URL` реальное HTTPS-имя, для которого выдан сертификат. Направь на сервис TCP 443 с сохранением TLS до пода. При смене ключей, сертификата или пароля перезапусти под.

Для скачивания образов самого кластера учитывай порядок запуска. Если доступ к образам зависит от работающего пода Retriever, заранее обеспечь загрузку образов, необходимых для старта узлов, сети, самого Retriever и его зависимостей.

Настройка клиентов вынесена в [инструкции по реестрам](containers.md) и [пакетным менеджерам](sources.md).
