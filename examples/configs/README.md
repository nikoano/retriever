# Примеры конфигураций Retriever

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

Для каждого сценария есть два варианта с одинаковыми настройками — полный YAML-файл и список переменных окружения в `.env`. Для запуска достаточно одного из них. Один процесс Retriever может обслуживать несколько входов.

[Прокси](#прокси) · [SSH и туннели](#ssh-и-tcp-туннели) · [Зеркало](#зеркало) · [Кеш](#кеш-зеркала) · [Значения переменных](#значения-переменных)

## Быстрый запуск

Команды выполняются из корня репозитория. Оба варианта ниже запускают локальный SOCKS5 на `127.0.0.1:1080`. Для запуска нужен свободный порт 1080. Перед проверкой стоит убедиться, что в окружении не остались `RETR_CONFIG` и другие переменные `RETR_*` от предыдущего запуска.

**С файлом**

```sh
retriever check -c examples/configs/socks.yaml
retriever run -c examples/configs/socks.yaml
```

**Через окружение**

```sh
(
  set -ea
  . ./examples/configs/socks.env
  retriever check
  retriever run
)
```

Retriever сам не читает `.env`. Команда `.` выполняет содержимое файла в оболочке, поэтому перед запуском важно проверить файл. Параметр `-a` экспортирует переменные, а скобки ограничивают их действие этим запуском.

Подключение можно проверить в другом терминале.

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

Для другого сценария вместо `socks` в имени файла указывается название выбранной конфигурации. Переменные окружения из таблицы нужно задать до запуска. Например, для [локального зеркала](mirror-local.yaml) достаточно пароля. В этом примере его запрашивает Bash.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
retriever check -c examples/configs/mirror-local.yaml
retriever run -c examples/configs/mirror-local.yaml
```

Проверить зеркало можно из другого терминала командой `curl -fu reader http://127.0.0.1:8080/v2/`. Для входа нужен тот же пароль.

В Compose файл `.env` можно подключить через поле `env_file` сервиса. В `docker run --env-file` кавычки и подстановки обрабатываются иначе. Для Docker и Podman есть [готовые команды](../../docs/deploy.md). Манифесты развёртывания находятся [на уровень выше](../).

## Прокси

Входы SOCKS5 и HTTP используют порты 1080 и 3128 на loopback, если не указан другой адрес. В именах с `via` последний компонент обозначает выход. В `proxy-tls` и `proxy-acme` шифруется подключение клиента к Retriever.

| Сценарий | Конфигурация | Переменные окружения |
|---|---|---|
| Локальный SOCKS5 на 1080 с прямым выходом | [socks.yaml](socks.yaml) · [.env](socks.env) | — |
| Локальный SOCKS5 на 1080 с [UDP ASSOCIATE](../../docs/udp.md) и прямым выходом | [socks-udp.yaml](socks-udp.yaml) · [.env](socks-udp.env) | — |
| Локальный HTTP-прокси с CONNECT на 3128 | [http.yaml](http.yaml) · [.env](http.env) | — |
| SOCKS5 и HTTP на loopback с логином `proxy` и паролем | [proxy-auth.yaml](proxy-auth.yaml) · [.env](proxy-auth.env) | `PROXY_PASSWORD` |
| Входящий HTTPS-прокси на порту 8443 с логином `proxy` и сертификатом из PEM-файла | [proxy-tls.yaml](proxy-tls.yaml) · [.env](proxy-tls.env) | `PROXY_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| HTTPS-прокси на 443, логин `proxy` и автоматический сертификат | [proxy-acme.yaml](proxy-acme.yaml) · [.env](proxy-acme.env) | `PROXY_PASSWORD`, `PROXY_DOMAIN` |
| HTTP на 3128 через SOCKS5 на 1081 с авторизацией на выходе | [proxy-via-socks5.yaml](proxy-via-socks5.yaml) · [.env](proxy-via-socks5.env) | `UPSTREAM_PASSWORD` |
| SOCKS5 на 1080 через HTTP CONNECT на 3129 | [proxy-via-http.yaml](proxy-via-http.yaml) · [.env](proxy-via-http.env) | — |
| SOCKS5 на 1080 через HTTPS-прокси с авторизацией | [proxy-via-https.yaml](proxy-via-https.yaml) · [.env](proxy-via-https.env) | `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| Два локальных входа с основным SOCKS5 и резервным HTTP-прокси | [proxy-failover.yaml](proxy-failover.yaml) · [.env](proxy-failover.env) | — |

## SSH и TCP-туннели

Для соединения двух экземпляров Retriever подходят конфигурации `server` и `client`. Для подключения к существующему серверу OpenSSH предусмотрены `ssh-openssh` и `mirror-via-ssh`. Создание ключей и проверка отпечатка описаны в [инструкции SSH](../../docs/ssh.md).

| Сценарий | Конфигурация | Переменные окружения |
|---|---|---|
| SSH-сервер Retriever на 2222 для пользователя `relay`, без обратных пробросов | [server.yaml](server.yaml) · [.env](server.env) | [SSH-сервер](#значения-переменных) |
| SSH-сервер на 2222 для `relay` с ключами из окружения | [server-content.yaml](server-content.yaml) · [.env](server-content.env) | `SSH_HOST_KEY_CONTENT`, `SSH_AUTHORIZED_KEYS_CONTENT` |
| SSH-сервер с обратными пробросами только на loopback | [server-reverse.yaml](server-reverse.yaml) · [.env](server-reverse.env) | [SSH-сервер](#значения-переменных) |
| SSH-сервер разрешает клиенту открыть удалённый порт на внешнем интерфейсе | [server-gateway.yaml](server-gateway.yaml) · [.env](server-gateway.env) | [SSH-сервер](#значения-переменных) |
| SOCKS5 и HTTP через обычный OpenSSH на 22 | [ssh-openssh.yaml](ssh-openssh.yaml) · [.env](ssh-openssh.env) | [SSH-клиент](#значения-переменных) |
| SOCKS5 через SSH на 2222 с проверкой по публичному ключу сервера | [ssh-server-host-key.yaml](ssh-server-host-key.yaml) · [.env](ssh-server-host-key.env) | `SSH_HOST`, `SSH_USER`, `SSH_CLIENT_KEY`, `SSH_SERVER_HOST_KEY` |
| SOCKS5 через SSH на 2222 с содержимым `known_hosts` из окружения | [ssh-known-hosts-content.yaml](ssh-known-hosts-content.yaml) · [.env](ssh-known-hosts-content.env) | `SSH_HOST`, `SSH_USER`, `SSH_CLIENT_KEY`, `SSH_KNOWN_HOSTS_CONTENT` |
| SOCKS5 через пул Retriever, который поддерживает от 1 до 8 SSH-соединений | [ssh-pool.yaml](ssh-pool.yaml) · [.env](ssh-pool.env) | [SSH-клиент](#значения-переменных) |
| Прямой TCP-проброс с порта 15432 на `db.example.org:5432`. В примере требуется заменить адрес назначения | [tunnel.yaml](tunnel.yaml) · [.env](tunnel.env) | — |
| Два TCP-проброса через SSH к портам 5432 и 6379 на сервере | [ssh-tunnel.yaml](ssh-tunnel.yaml) · [.env](ssh-tunnel.env) | [SSH-клиент](#значения-переменных) |
| Обратный проброс с 127.0.0.1:18080 сервера на 127.0.0.1:8080 клиента | [ssh-reverse.yaml](ssh-reverse.yaml) · [.env](ssh-reverse.env) | [SSH-клиент](#значения-переменных) |
| Обратный проброс на явно заданный адрес и порт сервера | [ssh-gateway.yaml](ssh-gateway.yaml) · [.env](ssh-gateway.env) | [SSH-клиент](#значения-переменных), `REVERSE_LISTEN` |
| SOCKS5, HTTP и зеркало через общий SSH-пул Retriever. В простое пул может закрыть все соединения | [client.yaml](client.yaml) · [.env](client.env) | [SSH-клиент](#значения-переменных), `MIRROR_PASSWORD` |

### Ключи SSH из окружения

В трёх примерах с ключами из окружения переменные содержат текст ключей с сохранением переводов строк. В примерах используются закрытые ключи OpenSSH без парольной фразы. Передавать значения лучше из хранилища секретов. Окружение контейнера и вывод `docker compose config` могут содержать ключи.

- На клиенте `SSH_CLIENT_KEY` содержит закрытый ключ клиента. Для подключения к `server-content` нужны `SSH_HOST` без порта и `SSH_USER=relay`.
- В `ssh-server-host-key` переменная `SSH_SERVER_HOST_KEY` содержит проверенный публичный ключ сервера в одну строку (`ssh-ed25519 AAAA…`) без имени хоста. Файл `known_hosts` не требуется.
- В `ssh-known-hosts-content` переменная `SSH_KNOWN_HOSTS_CONTENT` содержит текст проверенного `known_hosts` с записью для `[ssh.example.org]:2222`. Имя хоста должно совпадать с `SSH_HOST`.
- На сервере `SSH_HOST_KEY_CONTENT` содержит закрытый ключ сервера, а `SSH_AUTHORIZED_KEYS_CONTENT` — разрешённые публичные ключи клиентов, по одному на строку. Закрытый ключ клиента остаётся на клиенте, закрытый ключ сервера — на сервере.

В клиентских `.env` обратная косая черта перед `$` откладывает подстановку ключей до запуска Retriever. Например, `\${SSH_CLIENT_KEY}` попадает в `RETR_UPSTREAMS` как `${SSH_CLIENT_KEY}`. Retriever подставляет текст ключа после разбора списка. В sh и Bash для этого переменные с ключами должны быть экспортированы до запуска.

В Compose поле `env_file` само по себе не передаёт переменные хоста, на которые ссылается Retriever. Для клиентского `.env` в секции `environment` нужны имена двух переменных с ключами. Фрагмент настроек сервиса для Compose-файла в корне репозитория приведён ниже.

```yaml
env_file:
  - ./examples/configs/ssh-server-host-key.env
environment:
  - SSH_CLIENT_KEY
  - SSH_SERVER_HOST_KEY
```

Для `ssh-known-hosts-content.env` вместо `SSH_SERVER_HOST_KEY` указывается `SSH_KNOWN_HOSTS_CONTENT`. В `server-content.env` оболочка или Compose сразу подставляет значения в `RETR_SERVER__HOST_KEY_CONTENT` и `RETR_SERVER__AUTHORIZED_KEYS_CONTENT`. Повторно передавать их через `environment` не нужно. Если исходные переменные экспортированы в оболочке, после подключения `server-content.env` в подоболочке можно выполнить `unset SSH_HOST_KEY_CONTENT SSH_AUTHORIZED_KEYS_CONTENT` до запуска Retriever.

## Зеркало

Все варианты поддерживают встроенные источники. Docker, Maven, npm, PyPI и другие клиенты используют разные [адреса на одном зеркале](../../docs/sources.md). Если не указано иное, зеркало слушает `127.0.0.1:8080`. Логин для явных путей — `reader`.

| Сценарий | Конфигурация | Переменные окружения |
|---|---|---|
| Локальное зеркало на 8080 с паролем и прямым выходом | [mirror-local.yaml](mirror-local.yaml) · [.env](mirror-local.env) | `MIRROR_PASSWORD` |
| Локальное зеркало на 8080 и метрики Prometheus на 9090 с разными паролями | [metrics.yaml](metrics.yaml) · [.env](metrics.env) | `MIRROR_PASSWORD`, `METRICS_PASSWORD` |
| Зеркало в контейнере или за обратным прокси с источниками Helm Argo и Node.js | [mirror.yaml](mirror.yaml) · [.env](mirror.env) | `MIRROR_URL`, `MIRROR_PASSWORD` |
| Локальное зеркало без авторизации, только на 127.0.0.1 | [mirror-no-auth.yaml](mirror-no-auth.yaml) · [.env](mirror-no-auth.env) | — |
| HTTPS-зеркало на порту 8443. Сертификат и ключ загружаются из файлов | [mirror-tls.yaml](mirror-tls.yaml) · [.env](mirror-tls.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| Зеркало на 443 с автоматическим получением сертификата | [mirror-acme.yaml](mirror-acme.yaml) · [.env](mirror-acme.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD` |
| Зеркало через SOCKS5 на 1081 | [mirror-via-socks5.yaml](mirror-via-socks5.yaml) · [.env](mirror-via-socks5.env) | `MIRROR_PASSWORD` |
| Зеркало через HTTP CONNECT на 3129 | [mirror-via-http.yaml](mirror-via-http.yaml) · [.env](mirror-via-http.env) | `MIRROR_PASSWORD` |
| Зеркало через HTTPS-прокси с авторизацией | [mirror-via-https.yaml](mirror-via-https.yaml) · [.env](mirror-via-https.env) | `MIRROR_PASSWORD`, `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| Зеркало через OpenSSH на 22 без локального прокси | [mirror-via-ssh.yaml](mirror-via-ssh.yaml) · [.env](mirror-via-ssh.env) | [SSH-клиент](#значения-переменных), `MIRROR_PASSWORD` |
| Основной выход через SSH на 2222, резервный через SOCKS5 на 1081 | [mirror-failover.yaml](mirror-failover.yaml) · [.env](mirror-failover.env) | [SSH-клиент](#значения-переменных), `MIRROR_PASSWORD` |

## Кеш зеркала

В каждом примере локальное зеркало сохраняет файлы в `./cache`. Без секции `cache` Retriever передаёт файлы потоком. Если задан только TTL, размер кеша не ограничен, поэтому на диске нужен запас свободного места.

| Сценарий | Конфигурация | Переменные окружения |
|---|---|---|
| Вытеснение по LRU при достижении 2 ГиБ | [mirror-cache-lru.yaml](mirror-cache-lru.yaml) · [.env](mirror-cache-lru.env) | `MIRROR_PASSWORD` |
| Хранение до суток без ограничения размера | [mirror-cache-ttl.yaml](mirror-cache-ttl.yaml) · [.env](mirror-cache-ttl.env) | `MIRROR_PASSWORD` |
| Общий лимит 2 ГиБ и срок хранения до 7 дней | [mirror-cache.yaml](mirror-cache.yaml) · [.env](mirror-cache.env) | `MIRROR_PASSWORD` |

## Значения переменных

- **SSH-клиент с файлами** — `SSH_HOST` без порта, имя пользователя `SSH_USER`, путь к закрытому ключу без парольной фразы `SSH_KEY` и путь к проверенному файлу known_hosts `SSH_KNOWN_HOSTS`. Для подключения к серверу Retriever в этих примерах нужны `SSH_USER=relay` и запись `[хост]:2222` в known_hosts. Для OpenSSH используется порт 22.
- **SSH-сервер с файлами** — `SSH_HOST_KEY` задаёт путь к закрытому ключу сервера, а `SSH_AUTHORIZED_KEYS` — к списку разрешённых публичных ключей клиентов. Во всех примерах сервер слушает `0.0.0.0:2222`.
- **Обратный туннель** — конфигурация клиента `ssh-reverse` работает в паре с `server-reverse`. Чтобы открыть порт за пределами loopback, нужны `ssh-gateway` и `server-gateway`. Переменная `REVERSE_LISTEN` задаёт IP-адрес и порт на сервере. При значении `0.0.0.0:18080` к локальному сервису клиента сможет обратиться любой, кому доступен этот порт сервера.
- **Прокси** — `PROXY_PASSWORD` защищает вход в Retriever. Для подключения к внешнему прокси с авторизацией в примерах используются логин `upstream` и пароль `UPSTREAM_PASSWORD`. Для HTTPS-прокси переменная `UPSTREAM_ADDRESS` задаёт адрес без схемы, например `proxy.example.org:443`. Примеры с адресами `127.0.0.1:1081` и `127.0.0.1:3129` предполагают, что на этих портах уже работают прокси.
- **Зеркало** — `MIRROR_PASSWORD` задаёт отдельный пароль. Для конфигурации `mirror` нужен `MIRROR_URL` с протоколом и без завершающего слеша. В этом варианте зеркало принимает HTTP-запросы на `0.0.0.0:8080`. Важно ограничить доступ к порту на хосте или разместить зеркало за обратным HTTPS-прокси. Для работы на одной машине подходит `mirror-local`.
- **Метрики** — в примере `metrics` используются логин `prometheus` и отдельный пароль `METRICS_PASSWORD`. Проверка выполняется командой `curl -fu prometheus http://127.0.0.1:9090/metrics`. Для адресов вне loopback авторизация обязательна.
- **TLS** — `TLS_CERT` и `TLS_KEY` задают пути к PEM-файлам. В `MIRROR_DOMAIN` и `PROXY_DOMAIN` указываются доменные имена без схемы и порта. Для ACME сервер должен принимать внешние подключения на TCP-порту 443. Процессу Retriever нужно право на запись в `./acme`. Для тестовой выдачи сертификата используются `staging: true` и отдельный каталог. Подробности в [настройках TLS](../../docs/configuration.md#зеркало-и-tls).

Списки `upstreams` и `tunnels` задаются целиком в `RETR_UPSTREAMS` и `RETR_TUNNELS`. В файлах `.env` значения переменных внутри списков обычно подставляет оболочка или Compose. Исключение составляют [ключи SSH из окружения](#ключи-ssh-из-окружения). Для других значений с апострофом или переводом строки лучше выбрать YAML-файл того же сценария. В этом случае Retriever подставляет значения после разбора YAML. Реальные пароли и ключи нельзя сохранять в репозитории.
