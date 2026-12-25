# Запуск в контейнерах

[English](en/deploy.md) · [Русский](deploy.md) · [简体中文](zh-CN/deploy.md)

Контейнер `ghcr.io/nikoano/retriever` запускается с UID 65532. Для каждой среды достаточно **одного** варианта запуска. В каждой паре примеров настройки одного и того же зеркала передаются через файл YAML или переменные окружения.

[Другие сценарии с YAML и ENV](../examples/configs/README.md) включают прокси, SSH-сервер, TCP-туннели и зеркало с кешем.

В командах Docker и Podman на остановку контейнера отводится 35 секунд (`--stop-timeout 35`). Такой же срок задан в примерах Compose и Kubernetes. По умолчанию Retriever ждёт [завершения активных передач](configuration.md#завершение-работы) до 30 секунд. При изменении `shutdownTimeout` нужно оставить запас до принудительной остановки процесса.

## Docker и Podman

Команды рассчитаны на запуск из корня проекта. До публикации образа его можно [собрать локально](#сборка-образа) и заменить в командах `ghcr.io/nikoano/retriever:latest` на `retriever:local`. Для постоянной установки рекомендуется [проверить подпись](../SECURITY.md#проверка-выпуска) и закрепить digest.

Во всех примерах для Docker, Podman и Compose используются одни и те же переменные окружения. Следующие команды Bash запрашивают отдельный пароль для зеркала и задают его адрес.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
export MIRROR_URL=http://127.0.0.1:8080
```

Во всех вариантах порт HTTP доступен только на `127.0.0.1:8080`. Для удалённых клиентов нужен HTTPS на внешнем reverse proxy. В этом случае в `MIRROR_URL` указывается внешний адрес без завершающего слеша.

### С файлом конфигурации

В [mirror.yaml](../examples/configs/mirror.yaml) уже заданы порт, прямой выход, Helm-репозиторий Argo и каталог загрузок Node.js. Адрес зеркала и пароль Retriever подставляет из окружения.

```sh
docker run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
  -e MIRROR_PASSWORD -e MIRROR_URL \
  -v "$PWD/examples/configs/mirror.yaml:/etc/retriever/config.yaml:ro" \
  ghcr.io/nikoano/retriever:latest run -c /etc/retriever/config.yaml
```

```sh
podman run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
  -e MIRROR_PASSWORD -e MIRROR_URL \
  -v "$PWD/examples/configs/mirror.yaml:/etc/retriever/config.yaml:ro" \
  ghcr.io/nikoano/retriever:latest run -c /etc/retriever/config.yaml
```

На хостах с SELinux для отдельного файла настроек может понадобиться `:ro,Z`.

### Только переменные окружения

В этом варианте Retriever читает все настройки из переменных `RETR_*`. В примерах пароль экспортируется в окружение, а в командной строке передаётся только имя переменной. Так пароль не попадает в аргументы процесса.

```sh
export RETR_MIRROR__AUTH__PASSWORD="$MIRROR_PASSWORD"

docker run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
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

podman run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
  -e RETR_MIRROR__AUTH__PASSWORD \
  -e RETR_MIRROR__PUBLIC_URL="$MIRROR_URL" \
  -e RETR_MIRROR__LISTEN=0.0.0.0:8080 \
  -e RETR_UPSTREAMS='[{type: direct}]' \
  -e RETR_MIRROR__SOURCES__HELM__ARGO=https://argoproj.github.io/argo-helm/ \
  -e RETR_MIRROR__SOURCES__FIXED__NODE=https://nodejs.org/dist/ \
  ghcr.io/nikoano/retriever:latest run
```

Для проверки зеркала во втором терминале можно выполнить следующую команду. После ввода пароля по запросу `curl` ожидается ответ `{}`.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
```

## Compose

Для запуска через Compose нужны переменные из [первого шага](#docker-и-podman) и одна из двух команд ниже.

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

В обоих вариантах доступна проверка через `curl` и настроен встроенный healthcheck. Файловая система контейнера доступна только для чтения. Для кеша или автоматического TLS нужно смонтировать отдельный каталог с правом записи для UID 65532.

## Kubernetes

В целевом namespace до развёртывания нужны Secret `retriever-auth` с ключом `password` и TLS Secret `retriever-tls` с ключами `tls.crt` и `tls.key`. Пароль передаётся через `secretKeyRef`, сертификат и ключ монтируются в `/tls`.

Оба манифеста создают ConfigMap `retriever-config`, Deployment `retriever` и ClusterIP Service `retriever`. Для развёртывания достаточно одного манифеста. В его ConfigMap нужно заменить `mirror.example.com` на доменное имя зеркала.

- [С файлом конфигурации](../examples/kubernetes-file.yaml) — ключ `config.yaml` из ConfigMap монтируется в `/etc/retriever/config.yaml`. Внешний адрес задаёт `mirror.publicUrl`.
- [С переменными окружения](../examples/kubernetes.yaml) — `envFrom.configMapRef` передаёт поля `RETR_*` из ConfigMap. Внешний адрес задаёт `RETR_MIRROR__PUBLIC_URL`.

Входящие TCP-соединения нужно направить на порт 443 Service с сохранением TLS до пода. После изменения настроек, сертификата или пароля требуется перезапуск пода.

Если Retriever работает в том же кластере, который получает через него образы, важно исключить циклическую зависимость при старте. Образы для запуска узлов, сети, самого Retriever и его зависимостей должны быть доступны до запуска зеркала.

Настройка клиентов вынесена в [инструкции по реестрам](containers.md) и [пакетным менеджерам](sources.md).

## Сборка образа

Для сборки на Linux amd64 нужны Rust 1.100.1, musl-tools, компилятор C и CMake.

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --locked --release --target x86_64-unknown-linux-musl
out=$(mktemp -d)
cp LICENSE "$out/"
cp target/x86_64-unknown-linux-musl/release/retriever "$out/retriever-linux-amd64"
docker buildx build --platform linux/amd64 --load -t retriever:local -f .github/release.Dockerfile "$out"
```

Для Linux arm64 в командах используются `aarch64-unknown-linux-musl` и `arm64`. В GitHub Actions для каждой архитектуры выделен отдельный раннер. Для выпуска тег `vX.Y.Z` должен совпадать с версией пакета в `Cargo.toml` с префиксом `v`. Описание релиза берётся из раздела с соответствующим номером версии в русской версии [истории изменений](../CHANGELOG.md) (`CHANGELOG.md`). В GitHub Releases попадают бинарники, установщик, контрольные суммы, подписи и лицензия. В GHCR публикуется подписанный образ с тегом `X.Y.Z`. Обновление `latest` выполняется после успешного создания GitHub Release только для самой высокой стабильной версии. Выпуски выполняются по очереди. Если обновление тега образа завершилось ошибкой, опубликованный релиз остаётся доступен, а `latest` нужно сверить с подписанным digest. Бейдж размера в README показывает сумму сжатых слоёв linux/amd64 из файла `image-size.json` последнего релиза. При первой публикации стоит проверить видимость пакета в GitHub.

Если публикация прервалась, можно повторить запуск workflow с тем же тегом и коммитом. Задача возобновит загрузку файлов в собственный черновик. Для опубликованной версии файлы и версионный тег образа сохраняются. Если это старшая версия, задача проверит подпись образа и повторит назначение `latest`. Чужой черновик или релиз без отметки этой сборки прервёт выполнение.
