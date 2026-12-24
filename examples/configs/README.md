# Примеры конфигураций Retriever

Выбери один сценарий и один формат. Каждый YAML описывает весь экземпляр Retriever. Рядом лежит `.env` с теми же настройками для запуска без YAML. В одном процессе можно совмещать несколько входов.

[Прокси](#прокси) · [SSH и туннели](#ssh-и-tcp-туннели) · [Зеркало](#зеркало) · [Кеш](#кеш-зеркала) · [Значения переменных](#значения-переменных)

## Быстрый запуск

Выполняй команды из корня репозитория. Начни с локального SOCKS5 на `127.0.0.1:1080`. Убедись, что порт свободен, а в окружении нет `RETR_CONFIG` и других `RETR_*` от предыдущего запуска.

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

Команда `.` загружает проверенный тобой файл в оболочку. Параметр `-a` экспортирует переменные, а скобки ограничивают их действие этим запуском. Retriever сам не читает `.env`. В другом терминале проверь подключение.

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

Для другого сценария замени `socks` в имени файла и заранее экспортируй переменные из таблицы. Например, для [локального зеркала](mirror-local.yaml) достаточно задать пароль в Bash.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
retriever check -c examples/configs/mirror-local.yaml
retriever run -c examples/configs/mirror-local.yaml
```

Проверить зеркало можно командой `curl -fu reader http://127.0.0.1:8080/v2/`. Введи тот же пароль по запросу.

В Compose эти файлы `.env` подходят для `env_file` сервиса. В `docker run --env-file` кавычки и подстановки обрабатываются иначе. Для Docker и Podman используй [готовые команды](../../docs/deploy.md). Манифесты развёртывания находятся [на уровень выше](../).

## Прокси

Входы SOCKS5 и HTTP используют порты 1080 и 3128 на loopback, если не указан другой адрес. В именах с `via` последний компонент обозначает выход. В `proxy-tls` и `proxy-acme` шифруется подключение клиента к Retriever.

| Сценарий | Конфигурация | Что экспортировать |
|---|---|---|
| Локальный SOCKS5 на 1080 с прямым выходом | [socks.yaml](socks.yaml) · [.env](socks.env) | — |
| Локальный HTTP-прокси с CONNECT на 3128 | [http.yaml](http.yaml) · [.env](http.env) | — |
| SOCKS5 и HTTP на loopback с логином `proxy` и паролем | [proxy-auth.yaml](proxy-auth.yaml) · [.env](proxy-auth.env) | `PROXY_PASSWORD` |
| Входящий HTTPS-прокси на 8443, логин `proxy` и свои PEM-файлы | [proxy-tls.yaml](proxy-tls.yaml) · [.env](proxy-tls.env) | `PROXY_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| HTTPS-прокси на 443, логин `proxy` и автоматический сертификат | [proxy-acme.yaml](proxy-acme.yaml) · [.env](proxy-acme.env) | `PROXY_PASSWORD`, `PROXY_DOMAIN` |
| HTTP на 3128 через SOCKS5 на 1081 с авторизацией на выходе | [proxy-via-socks5.yaml](proxy-via-socks5.yaml) · [.env](proxy-via-socks5.env) | `UPSTREAM_PASSWORD` |
| SOCKS5 на 1080 через HTTP CONNECT на 3129 | [proxy-via-http.yaml](proxy-via-http.yaml) · [.env](proxy-via-http.env) | — |
| SOCKS5 на 1080 через HTTPS-прокси с авторизацией | [proxy-via-https.yaml](proxy-via-https.yaml) · [.env](proxy-via-https.env) | `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| Два локальных входа с основным SOCKS5 и резервным HTTP-прокси | [proxy-failover.yaml](proxy-failover.yaml) · [.env](proxy-failover.env) | — |

## SSH и TCP-туннели

Для связи двух экземпляров начни с пары `server` и `client`. Для уже работающего OpenSSH подойдут `ssh-openssh` или `mirror-via-ssh`. Создание ключей и проверка отпечатка описаны в [инструкции SSH](../../docs/ssh.md).

| Сценарий | Конфигурация | Что экспортировать |
|---|---|---|
| SSH-сервер Retriever на 2222 для пользователя `relay`, без обратных пробросов | [server.yaml](server.yaml) · [.env](server.env) | [SSH-сервер](#значения-переменных) |
| SSH-сервер с обратными пробросами только на loopback | [server-reverse.yaml](server-reverse.yaml) · [.env](server-reverse.env) | [SSH-сервер](#значения-переменных) |
| SSH-сервер разрешает клиенту открыть удалённый порт на внешнем интерфейсе | [server-gateway.yaml](server-gateway.yaml) · [.env](server-gateway.env) | [SSH-сервер](#значения-переменных) |
| SOCKS5 и HTTP через обычный OpenSSH на 22 | [ssh-openssh.yaml](ssh-openssh.yaml) · [.env](ssh-openssh.env) | [SSH-клиент](#значения-переменных) |
| SOCKS5 через Retriever с прогретым пулом от 1 до 8 соединений | [ssh-pool.yaml](ssh-pool.yaml) · [.env](ssh-pool.env) | [SSH-клиент](#значения-переменных) |
| Прямой TCP-проброс с порта 15432 на `db.example.org:5432` (замени на свой адрес) | [tunnel.yaml](tunnel.yaml) · [.env](tunnel.env) | — |
| Два TCP-проброса через SSH к портам 5432 и 6379 на сервере | [ssh-tunnel.yaml](ssh-tunnel.yaml) · [.env](ssh-tunnel.env) | [SSH-клиент](#значения-переменных) |
| Обратный проброс с 127.0.0.1:18080 сервера на 127.0.0.1:8080 клиента | [ssh-reverse.yaml](ssh-reverse.yaml) · [.env](ssh-reverse.env) | [SSH-клиент](#значения-переменных) |
| Обратный проброс на явно заданный адрес и порт сервера | [ssh-gateway.yaml](ssh-gateway.yaml) · [.env](ssh-gateway.env) | [SSH-клиент](#значения-переменных), `REVERSE_LISTEN` |
| SOCKS5, HTTP и зеркало через общий SSH-пул Retriever с нулевым минимумом | [client.yaml](client.yaml) · [.env](client.env) | [SSH-клиент](#значения-переменных), `MIRROR_PASSWORD` |

## Зеркало

Встроенные источники доступны во всех вариантах. Для Docker, Maven, npm, PyPI и остальных меняется [адрес в клиенте](../../docs/sources.md), отдельный сервер для каждого источника не нужен. Если не указано иное, зеркало слушает `127.0.0.1:8080`. Логин для явных путей — `reader`.

| Сценарий | Конфигурация | Что экспортировать |
|---|---|---|
| Локальное зеркало на 8080 с паролем и прямым выходом | [mirror-local.yaml](mirror-local.yaml) · [.env](mirror-local.env) | `MIRROR_PASSWORD` |
| Для контейнера или за reverse proxy. Включает источники Helm Argo и Node.js | [mirror.yaml](mirror.yaml) · [.env](mirror.env) | `MIRROR_URL`, `MIRROR_PASSWORD` |
| Локальное зеркало без авторизации, только на 127.0.0.1 | [mirror-no-auth.yaml](mirror-no-auth.yaml) · [.env](mirror-no-auth.env) | — |
| Зеркало на 8443 со своими сертификатом и ключом | [mirror-tls.yaml](mirror-tls.yaml) · [.env](mirror-tls.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| Зеркало на 443 с автоматическим получением сертификата | [mirror-acme.yaml](mirror-acme.yaml) · [.env](mirror-acme.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD` |
| Зеркало через SOCKS5 на 1081 | [mirror-via-socks5.yaml](mirror-via-socks5.yaml) · [.env](mirror-via-socks5.env) | `MIRROR_PASSWORD` |
| Зеркало через HTTP CONNECT на 3129 | [mirror-via-http.yaml](mirror-via-http.yaml) · [.env](mirror-via-http.env) | `MIRROR_PASSWORD` |
| Зеркало через HTTPS-прокси с авторизацией | [mirror-via-https.yaml](mirror-via-https.yaml) · [.env](mirror-via-https.env) | `MIRROR_PASSWORD`, `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| Зеркало через OpenSSH на 22 без локального прокси | [mirror-via-ssh.yaml](mirror-via-ssh.yaml) · [.env](mirror-via-ssh.env) | [SSH-клиент](#значения-переменных), `MIRROR_PASSWORD` |
| Основной выход через SSH на 2222, резервный через SOCKS5 на 1081 | [mirror-failover.yaml](mirror-failover.yaml) · [.env](mirror-failover.env) | [SSH-клиент](#значения-переменных), `MIRROR_PASSWORD` |

## Кеш зеркала

Каждый пример включает локальное зеркало и кеш в `./cache`. Без секции `cache` файлы передаются потоком. Для кеша только с TTL оставь место на диске, поскольку отдельного лимита размера нет.

| Сценарий | Конфигурация | Что экспортировать |
|---|---|---|
| Вытеснение по LRU при достижении 2 ГиБ | [mirror-cache-lru.yaml](mirror-cache-lru.yaml) · [.env](mirror-cache-lru.env) | `MIRROR_PASSWORD` |
| Хранение до суток без ограничения размера | [mirror-cache-ttl.yaml](mirror-cache-ttl.yaml) · [.env](mirror-cache-ttl.env) | `MIRROR_PASSWORD` |
| Общий лимит 2 ГиБ и срок хранения до 7 дней | [mirror-cache.yaml](mirror-cache.yaml) · [.env](mirror-cache.env) | `MIRROR_PASSWORD` |

## Значения переменных

- **SSH-клиент** — `SSH_HOST` без порта, `SSH_USER`, `SSH_KEY` (путь к приватному ключу без парольной фразы) и `SSH_KNOWN_HOSTS` (путь к проверенному файлу known_hosts). Для сервера Retriever в этих примерах укажи `SSH_USER=relay` и подготовь запись `[хост]:2222`. Для обычного OpenSSH используется порт 22.
- **SSH-сервер** — `SSH_HOST_KEY` и `SSH_AUTHORIZED_KEYS`, пути к закрытому ключу сервера и списку разрешённых публичных ключей клиентов. Все конфиги сервера слушают `0.0.0.0:2222`.
- **Обратный туннель** — используй `ssh-reverse` в паре с `server-reverse`. Для публикации вне loopback нужны `ssh-gateway` и `server-gateway`. В `REVERSE_LISTEN` передай IP и порт на сервере. При `0.0.0.0:18080` к локальному сервису клиента сможет обратиться любой, кому доступен этот порт сервера.
- **Прокси** — `PROXY_PASSWORD` защищает вход в Retriever. Для выхода с авторизацией примеры используют логин `upstream` и `UPSTREAM_PASSWORD`. Для HTTPS задай `UPSTREAM_ADDRESS` в формате `proxy.example.org:443`, без схемы. Адреса `127.0.0.1:1081` и `127.0.0.1:3129` предполагают уже работающие внешние прокси.
- **Зеркало** — `MIRROR_PASSWORD` задаёт отдельный пароль. В `mirror` передай `MIRROR_URL` с протоколом и без завершающего слеша. Этот вариант слушает `0.0.0.0:8080` по HTTP. Ограничь доступ к порту на хосте или поставь перед ним HTTPS reverse proxy. Для запуска на одной машине используй `mirror-local`.
- **TLS** — `TLS_CERT` и `TLS_KEY` содержат пути к PEM-файлам. `MIRROR_DOMAIN` и `PROXY_DOMAIN` — доменные имена без схемы и порта. Для ACME направь TCP 443 на Retriever и дай процессу доступ на запись в `./acme`. Для тестовой выдачи укажи `staging: true` и отдельный каталог. Подробности в [настройках TLS](../../docs/configuration.md#зеркало-и-tls).

Списки `upstreams` и `tunnels` задаются целиком в `RETR_UPSTREAMS` и `RETR_TUNNELS`. В файлах `.env` переменные внутри этих списков подставляет оболочка или Compose. Для значений с апострофом или переводом строки используй парный YAML. Retriever подставляет значения в уже разобранные строки YAML. Не сохраняй реальные пароли или ключи в репозитории.
