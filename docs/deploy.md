# Запуск в контейнерах

[English](en/deploy.md) · [Русский](deploy.md) · [简体中文](zh-CN/deploy.md)

Контейнер `ghcr.io/nikoano/retriever` запускается с UID 65532. Ниже приведены варианты запуска зеркала, [четырёх SOCKS5 через SSH](#multi-ssh) и [SmartDNS](#smartdns). Для каждого сервиса достаточно **одного** варианта с файлом YAML или переменными окружения.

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

В этих примерах Docker, Podman и Compose общий HTTP-порт зеркала доступен на хосте только по адресу `127.0.0.1:8080`. Для удалённых клиентов настройте HTTPS на внешнем reverse proxy и укажите внешний адрес без завершающего слеша в `MIRROR_URL`.

Для [выделенных источников](sources.md) включите TLS в самом Retriever и смонтируйте сертификат и ключ либо каталог ACME. Поддомены `host` используют основной порт. Для каждого `port` опубликуйте дополнительный TCP-порт контейнера с тем же номером. В Kubernetes добавьте соответствующие порты в Service. Убедитесь, что адрес в `mirror.listen` доступен из сети контейнера. В [едином примере](../examples/values.yaml) для запуска на хосте указан loopback.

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

## Multi-SSH

Один Deployment с одной репликой открывает четыре порта SOCKS5. Выберите один манифест с ConfigMap, [файл YAML](../examples/multi/kubernetes-file.yaml) или [переменные окружения](../examples/multi/kubernetes.yaml). Оба варианта используют одни имена ресурсов. До публикации образа `0.15.1` укажите доступный образ своей сборки.

В ConfigMap замените имена `ssh-*.example.org` и пользователя `relay`. Для каждого входа в `via` задан один выход. При сбое одного сервера его порт не переключится на соседний сервер. Для обновлений используется стратегия `Recreate`. При замене пода кратковременно прерываются все четыре маршрута.

| Выход | SSH-сервер | Порт пода и Service | NodePort |
|---|---|---:|---:|
| `de` | `ssh-de.example.org` | 1081 | 30081 |
| `fi` | `ssh-fi.example.org` | 1082 | 30082 |
| `nl` | `ssh-nl.example.org` | 1083 | 30083 |
| `us` | `ssh-us.example.org` | 1084 | 30084 |

Внутри namespace клиенты подключаются к Service `retriever-multi`, например `retriever-multi:1081`. Снаружи нужен IP узла и соответствующий [NodePort](https://kubernetes.io/docs/concepts/services-networking/service/#type-nodeport). При миграции можно заменить номера в `nodePort` на свои после освобождения этих портов прежними Service.

**Ограничьте доступ к портам узлов доверенной сетью.** У всех входов логин `proxy` и общий пароль. [SOCKS5 передаёт пароль без шифрования](https://www.rfc-editor.org/rfc/rfc1929.html#section-3) до Retriever. SSH защищает следующий участок соединения.

Подготовьте в том же namespace два [Secret](https://kubernetes.io/docs/concepts/configuration/secret/). В файле `known_hosts` должны быть проверенные ключи всех четырёх серверов. Для SSH нужен закрытый ключ без парольной фразы. Пароли прокси и панели должны различаться. Файлы паролей содержат по одному значению без завершающего перевода строки.

```sh
kubectl create secret generic retriever-multi-ssh \
  --from-file=id_ed25519=./id_ed25519 \
  --from-file=known_hosts=./known_hosts
kubectl create secret generic retriever-multi-auth \
  --from-file=socks-password=./socks-password \
  --from-file=dashboard-password=./dashboard-password
```

Если нужен общий [бот](telegram.md), перед запуском добавьте Secret `retriever-multi-telegram`. В ключе `token` хранится токен, в `admins` — список числовых ID в формате `[123456789]`, в `via` — список выходов, например `[fi, de]`. Без этого Secret бот выключен. Для изменения ConfigMap или секретов после установки нужно перезапустить под.

```sh
kubectl apply -f examples/multi/kubernetes-file.yaml
kubectl rollout status deployment/retriever-multi
kubectl port-forward service/retriever-multi-stats 9091:9091
```

В отдельном Service `retriever-multi-stats` типа ClusterIP доступна только панель. После проброса откройте `http://127.0.0.1:9091/stats` с любым логином и паролем из файла `dashboard-password`. Для JSON используется путь `/stats.json`. При прямом доступе по HTTP внутри кластера пароль передаётся без шифрования. Проверка готовности подтверждает доступность TCP-порта панели. Состояние SSH-серверов видно после подключения клиентов.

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
