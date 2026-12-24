# Запуск в контейнерах

Образ `ghcr.io/nikoano/retriever` запускается от UID 65532. Выбери **один** вариант настройки для своей среды. В каждой паре примеров меняется только способ передачи настроек. Файл YAML и переменные окружения описывают одно и то же зеркало.

[Другие сценарии с YAML и ENV](../examples/configs/README.md) включают прокси, SSH-сервер, TCP-туннели и зеркало с кешем.

## Docker и Podman

Запускай команды из корня проекта. Для проверки до публикации образа [собери его локально](#сборка-образа) и замени `ghcr.io/nikoano/retriever:latest` на `retriever:local`. Для постоянной установки закрепи версию или digest.

Подготовь переменные в Bash для любого из примеров Docker, Podman или Compose. Используй отдельный пароль для зеркала.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
export MIRROR_URL=http://127.0.0.1:8080
```

Каждый вариант публикует HTTP только на `127.0.0.1:8080`. Для удалённых клиентов настрой HTTPS на внешнем reverse proxy и укажи в `MIRROR_URL` внешний адрес без завершающего слеша.

### С файлом конфигурации

В [mirror.yaml](../examples/configs/mirror.yaml) уже заданы порт, прямой выход, Helm-репозиторий Argo и каталог загрузок Node.js. Адрес зеркала и пароль Retriever подставляет из окружения.

```sh
docker run --rm --read-only -p 127.0.0.1:8080:8080 \
  -e MIRROR_PASSWORD -e MIRROR_URL \
  -v "$PWD/examples/configs/mirror.yaml:/etc/retriever/config.yaml:ro" \
  ghcr.io/nikoano/retriever:latest run -c /etc/retriever/config.yaml
```

```sh
podman run --rm --read-only -p 127.0.0.1:8080:8080 \
  -e MIRROR_PASSWORD -e MIRROR_URL \
  -v "$PWD/examples/configs/mirror.yaml:/etc/retriever/config.yaml:ro" \
  ghcr.io/nikoano/retriever:latest run -c /etc/retriever/config.yaml
```

На хостах с SELinux для отдельного файла настроек может понадобиться `:ro,Z`.

### Только переменные окружения

В этом варианте передай все настройки через `RETR_*`. Чтобы пароль не попал в аргументы процесса, экспортируй его и передай в команду только имя переменной.

```sh
export RETR_MIRROR__AUTH__PASSWORD="$MIRROR_PASSWORD"

docker run --rm --read-only -p 127.0.0.1:8080:8080 \
  -e RETR_MIRROR__AUTH__PASSWORD \
  -e RETR_MIRROR__PUBLIC_URL="$MIRROR_URL" \
  -e RETR_MIRROR__LISTEN=0.0.0.0:8080 \
  -e RETR_UPSTREAMS='[{type: direct}]' \
  -e RETR_MIRROR__SOURCES__HELM__ARGO=https://argoproj.github.io/argo-helm/ \
  -e RETR_MIRROR__SOURCES__FIXED__NODE=https://nodejs.org/dist/ \
  ghcr.io/nikoano/retriever:latest run
```

```sh
export RETR_MIRROR__AUTH__PASSWORD="$MIRROR_PASSWORD"

podman run --rm --read-only -p 127.0.0.1:8080:8080 \
  -e RETR_MIRROR__AUTH__PASSWORD \
  -e RETR_MIRROR__PUBLIC_URL="$MIRROR_URL" \
  -e RETR_MIRROR__LISTEN=0.0.0.0:8080 \
  -e RETR_UPSTREAMS='[{type: direct}]' \
  -e RETR_MIRROR__SOURCES__HELM__ARGO=https://argoproj.github.io/argo-helm/ \
  -e RETR_MIRROR__SOURCES__FIXED__NODE=https://nodejs.org/dist/ \
  ghcr.io/nikoano/retriever:latest run
```

Проверь зеркало из второго терминала. Введи пароль по запросу `curl`. Ожидается ответ `{}`.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
```

## Compose

Используй переменные из [первого шага](#docker-и-podman). Выбери одну команду.

### С файлом конфигурации YAML

[compose.yaml](../examples/compose.yaml) монтирует [configs/mirror.yaml](../examples/configs/mirror.yaml) в контейнер.

```sh
docker compose -f examples/compose.yaml up -d
```

### Без отдельного файла настроек

[compose-env.yaml](../examples/compose-env.yaml) передаёт все настройки через переменные окружения.

```sh
docker compose -f examples/compose-env.yaml up -d
```

В обоих случаях работают та же проверка `curl` и встроенный healthcheck. В примерах файловая система контейнера доступна только для чтения. Для кеша или автоматического TLS смонтируй отдельный каталог с правом записи для UID 65532.

## Kubernetes

В целевом namespace заранее подготовь Secret `retriever-auth` с ключом `password` и TLS Secret `retriever-tls` с ключами `tls.crt` и `tls.key`. Пароль передаётся через `secretKeyRef`, сертификат и ключ монтируются в `/tls`.

Оба манифеста создают ConfigMap `retriever-config`, Deployment и ClusterIP Service `retriever`. Впиши своё HTTPS-имя вместо `mirror.example.com` в выбранный ConfigMap и примени только один манифест.

- [С файлом конфигурации](../examples/kubernetes-file.yaml) — ключ `config.yaml` из ConfigMap монтируется в `/etc/retriever/config.yaml`. Внешний адрес задаёт `mirror.publicUrl`.
- [С переменными окружения](../examples/kubernetes.yaml) — `envFrom.configMapRef` передаёт поля `RETR_*` из ConfigMap. Внешний адрес задаёт `RETR_MIRROR__PUBLIC_URL`.

Направь на Service TCP 443 с сохранением TLS до пода. При смене настроек, сертификата или пароля перезапусти под.

Если ноды получают образы через Retriever внутри того же кластера, заранее обеспечь загрузку образов, необходимых для старта узлов, сети, самого Retriever и его зависимостей.

Настройка клиентов вынесена в [инструкции по реестрам](containers.md) и [пакетным менеджерам](sources.md).

## Сборка образа

Для сборки на Linux amd64 нужны Rust, musl-tools, компилятор C и CMake.

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --locked --release --target x86_64-unknown-linux-musl
out=$(mktemp -d)
cp LICENSE "$out/"
cp target/x86_64-unknown-linux-musl/release/retriever "$out/retriever-linux-amd64"
docker buildx build --platform linux/amd64 --load -t retriever:local -f .github/release.Dockerfile "$out"
```

На Linux arm64 подставь `aarch64-unknown-linux-musl` и `arm64`. Для сборки обеих архитектур в GitHub Actions используется отдельный раннер для каждой. По тегу `vX.Y.Z` workflow публикует бинарники и SHA256SUMS в GitHub Releases, а образ с тегами `X.Y.Z` и `latest` в GHCR. При первой публикации проверь видимость пакета в GitHub.
