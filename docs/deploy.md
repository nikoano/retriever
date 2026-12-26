# Запуск в контейнерах

[English](en/deploy.md) · [Русский](deploy.md) · [简体中文](zh-CN/deploy.md)

Контейнер `ghcr.io/nikoano/retriever` запускается с UID 65532. Ниже приведены варианты запуска зеркала и [SmartDNS](#smartdns). Для каждого сервиса достаточно **одного** варианта с файлом YAML или переменными окружения.

[Другие сценарии с YAML и ENV](../examples/configs/README.md) включают прокси, SSH-сервер, TCP-туннели и зеркало с кешем.

В командах Docker и Podman на остановку контейнера отводится 35 секунд (`--stop-timeout 35`). Такой же срок задан в примерах Compose и Kubernetes. По умолчанию Retriever ждёт [завершения активных передач](configuration.md#завершение-работы) до 30 секунд. При изменении `shutdownTimeout` нужно оставить запас до принудительной остановки процесса.

## Docker и Podman

Команды рассчитаны на запуск из корня проекта. До публикации образа его можно [собрать локально](#сборка-образа) и заменить в командах `ghcr.io/nikoano/retriever:latest` на `retriever:local`. Для постоянной установки рекомендуется [проверить подпись](../SECURITY.md#проверка-выпуска) и закрепить digest.

Во всех примерах зеркала для Docker, Podman и Compose используются одни и те же переменные окружения. Следующие команды Bash запрашивают отдельный пароль для зеркала и задают его адрес.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
export MIRROR_URL=http://127.0.0.1:8080
```

Во всех примерах зеркала порт HTTP доступен только на `127.0.0.1:8080`. Для удалённых клиентов нужен HTTPS на внешнем reverse proxy. В этом случае в `MIRROR_URL` указывается внешний адрес без завершающего слеша.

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

## SmartDNS

Примеры [SmartDNS](smart-dns.md) запускают один экземпляр с профилями `openai` и `youtube`. TCP 443 снаружи направляется на 8443 для DoH, SNI и проверки ACME. TCP 853 направляется на 8853 для DoT. Обычный DNS на порту 53 выключен. Для [TLS-ALPN-01](https://letsencrypt.org/docs/challenge-types/) входящий TLS должен доходить до Retriever без расшифровки на балансировщике.

Перед запуском нужно заменить три демонстрационных значения.

| Переменная Compose | Пример в ConfigMap | Что указать |
|---|---|---|
| `SMART_DNS_DOMAIN` | `dns.example.com` | Публичное имя резолвера с записью A для внешнего адреса сервера или балансировщика |
| `SMART_DNS_IP` | `203.0.113.10` | Внешний IP, по которому клиенты смогут подключиться к SNI-прокси на TCP 443 |
| `SMART_DNS_ALLOW` | `198.51.100.0/24` | Исходный IP клиента или сеть CIDR для доступа к DNS и SNI |

DNS и SNI работают без пароля. Обе секции `access.allow` должны разрешать адрес клиента. В Compose одна переменная задаёт один IP или одну сеть для обоих списков. Для нескольких адресов можно указать массивы непосредственно в настройках. Важно, чтобы балансировщик сохранял IP клиента, иначе правило будет применяться к адресу балансировщика. Ограничения на уровне Retriever пропускают проверку ACME. Сетевой экран также должен пропускать её на TCP 443.

### SmartDNS в Compose

Из корня репозитория после замены значений можно запустить [манифест с YAML](../examples/smart-dns/compose.yaml), который монтирует [config.yaml](../examples/smart-dns/config.yaml) только для чтения.

```sh
export SMART_DNS_DOMAIN=dns.example.com
export SMART_DNS_IP=203.0.113.10
export SMART_DNS_ALLOW=198.51.100.0/24
docker compose -f examples/smart-dns/compose.yaml up -d
```

Для [варианта с переменными окружения](../examples/smart-dns/compose-env.yaml) в последней команде вместо `compose.yaml` используется `compose-env.yaml`. Именованный том `state` монтируется в `/home/nonroot`. Docker создаёт новый том с правами из образа. При использовании существующего тома нужно обеспечить запись для UID 65532. Обычный `docker compose down` сохраняет том, флаг `-v` удаляет его.

### SmartDNS в Kubernetes

Достаточно одного манифеста — [ConfigMap с YAML](../examples/smart-dns/kubernetes-file.yaml) или [ConfigMap с переменными окружения](../examples/smart-dns/kubernetes.yaml). В выбранном файле нужно заменить значения из таблицы, включая обе записи `198.51.100.0/24`. После подготовки файла для варианта с YAML команда выглядит так.

```sh
kubectl apply -f examples/smart-dns/kubernetes-file.yaml
```

Нужны поддержка `LoadBalancer` с передачей TCP и класс хранения по умолчанию либо явный `storageClassName` в PVC. Для сохранения IP клиента задан `externalTrafficPolicy: Local`. Если внешний адрес стал известен только после создания Service, нужно скорректировать DNS и ConfigMap, повторно применить файл и перезапустить Deployment `retriever-smart-dns`. Постоянный том на 1 ГиБ должен поддерживать `fsGroup: 65532` или заранее разрешать запись этому пользователю. Стратегия `Recreate` исключает одновременную запись двумя подами при обновлении.

### Состояние и проверка

В обоих вариантах корневая файловая система доступна только для чтения. Рабочий каталог `/home/nonroot` находится на постоянном томе. В `./acme` хранятся сертификаты и закрытые ключи. Для [внешних списков и GeoIP](routing.md) уже задан каталог `./smartdns`, сами загрузки по умолчанию выключены. При первом запуске без кеша с включёнными загрузками потребуется доступ к их источникам.

Проверки Compose и Kubernetes запускают `retriever health` для локальных TCP-портов. Даже после успешной проверки выпуск сертификата может ещё продолжаться. С разрешённого устройства нужно [отдельно проверить сертификат и DNS-ответы](smart-dns.md#подключение-телефона).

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
