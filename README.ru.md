# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

[![CI](https://github.com/nikoano/retriever/actions/workflows/build.yml/badge.svg)](https://github.com/nikoano/retriever/actions/workflows/build.yml)
[![Релиз](https://img.shields.io/github/v/release/nikoano/retriever)](https://github.com/nikoano/retriever/releases/latest)
[![Лицензия](https://img.shields.io/github/license/nikoano/retriever)](LICENSE)
[![Размер образа (linux/amd64)](https://img.shields.io/endpoint?url=https%3A%2F%2Fgithub.com%2Fnikoano%2Fretriever%2Freleases%2Flatest%2Fdownload%2Fimage-size.json)](https://github.com/nikoano/retriever/pkgs/container/retriever)

<img src="assets/retriever.gif" align="right" width="400" alt="21 фотография собак. На первом кадре лабрадор-ретривер">

**Один бинарник для Linux объединяет SOCKS5, HTTP- и HTTPS-прокси, VLESS с TLS или REALITY, SSH-туннели, SmartDNS и зеркало репозиториев для чтения.** Их можно запускать независимо или использовать общий список выходов. Для выхода по SSH достаточно обычного OpenSSH.

**По умолчанию образы и пакеты на диск не записываются.** Retriever передаёт их потоком от источника. Для повторных загрузок можно включить дисковый кеш с ограничением по размеру, сроку хранения или обоим параметрам. При промахе кеша нужен доступ к источнику.

<br clear="right">

## Установка

Установщик для Linux amd64 и arm64 скачивает [последний релиз](https://github.com/nikoano/retriever/releases/latest), сверяет SHA-256 и запускает службу systemd или OpenRC. Команда доступна после публикации первого релиза. Перед запуском от root стоит проверить содержимое [install.sh](https://github.com/nikoano/retriever/releases/latest/download/install.sh).

При установке и обновлении скрипт дополнительно проверяет подпись скачанного бинарника, если доступен Cosign 3. Без Cosign остаются предупреждение и проверка SHA-256. Команда ниже использует скрипт последнего релиза. Чтобы проверить издателя до запуска кода от root, можно использовать [подписанный релиз](SECURITY.md#проверка-выпуска).

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install
```

Если имя `retr` свободно, установщик создаёт короткую команду для запуска Retriever. Если установщик сообщил, что имя занято, во всех командах ниже вместо `retr` нужно использовать `/usr/local/bin/retriever`. Для контейнеров есть [примеры запуска в Docker, Compose, Podman и Kubernetes](docs/deploy.md).

Команда `sudo retr update` обновляет службу. Команда `sudo retr uninstall` удаляет её с сохранением данных. С флагом `--purge` установщик также удаляет настройки и рабочие каталоги зарегистрированных экземпляров.

Если GitHub недоступен, для [обновления](docs/install.md) можно указать доверенный локальный файл через `--from` или HTTPS-каталог конкретного релиза через `--mirror`.

## Использование

### Локальный SOCKS5

При первой установке без готовой конфигурации служба слушает `127.0.0.1:1080` и выходит в интернет напрямую. Подключиться может любой локальный пользователь.

```sh
sudo retr status
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

### Проверка зеркала

Этот пример для Bash запускает зеркало в отдельном процессе на локальном порту. При запуске оболочка запрашивает пароль для зеркала. Основная служба продолжает работать с прежними настройками. Остановить зеркало можно сочетанием Ctrl+C.

```bash
(
  read -rs -p 'Mirror password: ' RETR_MIRROR__AUTH__PASSWORD
  export RETR_MIRROR__AUTH__PASSWORD
  export RETR_MIRROR__LISTEN=127.0.0.1:8080
  export RETR_MIRROR__PUBLIC_URL=http://127.0.0.1:8080
  export RETR_UPSTREAMS='[{type: direct}]'
  retriever run
)
```

Команды проверки выполняются в другом терминале. При каждом вызове `curl` запрашивает пароль, заданный при запуске зеркала.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
curl -fu reader http://127.0.0.1:8080/pypi/simple/pip/
```

Для удалённого доступа к зеркалу нужен HTTPS. Поле `mirror.publicUrl` задаёт внешний адрес без завершающего слеша. На его основе Retriever формирует ссылки на файлы. По умолчанию зеркало требует пароль. Флаг `--no-auth` отключает проверку только для зеркала. Для npm и PyPI в этом режиме обязательны явные пути.

### Поддерживаемые источники

- Docker Hub, Quay, GHCR, registry.k8s.io
- Maven Central, Gradle Plugin Portal, Gradle Distributions, Helm
- npm, PyPI, Cargo, Go Modules, NuGet, RubyGems, Composer
- Debian, Ubuntu, Alpine Linux, Fedora
- GitHub Releases

Одно зеркало обслуживает несколько источников. Retriever определяет источник по пути запроса или специальному логину. Для образов OCI containerd передаёт исходный реестр через `ns`. В Docker реестр указывается в имени образа. По умолчанию используется Docker Hub. Зеркало поддерживает публичные образы.

```sh
docker login mirror.example.com -u reader
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

## Настройка

После изменения `/etc/retriever/config.yaml` нужно проверить конфигурацию от имени пользователя службы из её рабочего каталога. Так проверяются права на файлы ключей и относительные пути. Если проверка прошла, можно перезапустить службу и посмотреть журнал.

```sh
sudo -u retriever sh -c 'cd /var/lib/retriever/config && retriever check --config /etc/retriever/config.yaml'
sudo retr restart
sudo retr logs
```

### Исходящие подключения

Retriever перебирает выходы в порядке их объявления. Поддерживаются прямой выход, SOCKS5, HTTP CONNECT, HTTPS, SSH и VLESS. Вариант `direct` подходит только для сетей, где разрешены прямые подключения.

Для этого примера нужны два работающих прокси на локальной машине — основной SOCKS5 на порту 1081 и резервный HTTP на порту 3129.

```yaml
socks:
  listen: 127.0.0.1:1080
http:
  listen: 127.0.0.1:3128
upstreams:
  - type: socks5
    address: 127.0.0.1:1081
  - type: http
    address: 127.0.0.1:3129
```

Приложение подключается к локальному SOCKS5. Retriever передаёт TCP через удалённый [HTTPS-прокси](docs/https.md) или [VLESS](docs/vless.md).

На порту HTTPS-прокси можно разместить один из пяти встроенных многостраничных сайтов или собственную статику. Для встроенной темы достаточно задать `http.site.theme`, например `ceramics`. Файлы сайта уже входят в бинарник. Для CONNECT нужны логин и пароль.

VLESS слушает отдельный порт и проверяет секретный UUID. Клиент и сервер поддерживают TLS и REALITY. В обоих режимах можно включить Vision. Все четыре варианта проверены между двумя экземплярами Retriever и в обе стороны с Xray-core и sing-box.

[Ключи SSH](docs/ssh.md#ключи-из-yaml-и-окружения) можно передавать путями к файлам или текстом в YAML и ENV. Для проверки сервера можно указать `serverHostKey` из файла `.pub`, `knownHosts` или `knownHostsContent`. Без этих полей клиент ищет запись в `~/.ssh/known_hosts` пользователя процесса. Неизвестный ключ отклоняется.

В [SOCKS5](docs/udp.md) можно дополнительно включить UDP через `socks.udp: true`. Для этого нужен выход `direct` или `socks5` и доступ к динамическому порту. [Метрики Prometheus](docs/metrics.md) включаются отдельно, например аргументом `--metrics-listen 127.0.0.1:9091`. По умолчанию обе возможности выключены.

При [`dns.mode: auto`](docs/configuration.md#dns) зеркало использует системный DNS для `direct` и DNS over HTTPS (DoH) для остальных выходов. Обычный прокси может передать имя удалённой стороне. В режиме `doh` серверы задаются [общим списком](examples/configs/mirror-doh.yaml), режим `system` отключает DoH.

### SmartDNS

[SmartDNS](docs/smart-dns.md) принимает запросы DoT и DoH без пароля. На Android в настройке «Частный DNS» указывается имя сервера. [Без правил](examples/configs/dns-only.yaml) клиент получает обычные DNS-ответы. Для локальной сети есть [обычный DNS по UDP и TCP](examples/configs/dns-plain.yaml).

[Правила](docs/routing.md) выбирают маршрут по домену, сети или стране IP. Для выбранных сайтов Retriever пересылает TLS на TCP 443 по имени сайта (SNI). Остальные сайты открываются напрямую. [Пример для одного VPS](examples/configs/smart-dns.yaml). Доступ к DNS и SNI можно ограничить раздельно по IP клиентов.

### Управление через Telegram

[Встроенный бот](docs/telegram.md) включается секцией `telegram`. В личном чате администратор может проверить маршрут домена, посмотреть статистику, состояние выходов и срок действия сертификатов, обновить списки или очистить кеш. Бот работает через long polling без входящего порта. Статистика хранится в памяти.

В мастере можно собрать конфигурацию кнопками, импортировать YAML и применить временные настройки. Они хранятся в памяти до перезапуска процесса. Бот сохраняет связь через исходную секцию `telegram` и транспорт, выбранный при запуске. После отдельного подтверждения бот отправляет в Telegram исходную конфигурацию, временные настройки или черновик в формате YAML **со всеми секретами**.

Перед каждым применением Doctor проверяет выходы черновика. Если проверка не удалась для всех настроенных выходов, службы остаются без изменений. Для пробного запуска можно включить автооткат к предыдущим настройкам через пять минут. Кнопка «Оставить конфигурацию» отменяет только таймер.

### Приоритет настроек и кеш

Приоритет настроек от высшего к низшему — CLI, переменные `RETR_`, YAML. Например, `--set cache.maxSize=2GiB` и `RETR_CACHE__MAX_SIZE=2GiB` задают одно поле. Для включения кеша нужно ограничить его размер или срок хранения файлов. В кеш попадают только полностью загруженные файлы, для которых разрешено кеширование.

Кеш работает только для зеркала. Если в конфигурации есть секция `mirror`, кеш можно включить следующим блоком.

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

## Сборка и установка из исходников

В [rust-toolchain.toml](rust-toolchain.toml) закреплён Rust 1.100.1. Для сборки на Linux нужны rustup, компилятор C и CMake. Команды выполняются из корня репозитория. Если служба уже слушает порт 1080, перед запуском последней команды нужно указать свободный порт в `local.yaml`.

```sh
cargo build --release --locked
./target/release/retriever generate-config > local.yaml
./target/release/retriever check -c local.yaml
./target/release/retriever run -c local.yaml
```

Для первой установки из собранного бинарника нужно остановить запущенный в терминале процесс и выполнить `sudo ./target/release/retriever install`.

## Инструкции и примеры

Все руководства доступны на русском, английском и упрощённом китайском. Ссылки для переключения языка есть в начале каждой страницы.

- [CLI, TLS и кеш](docs/configuration.md) · [Linux](docs/install.md) · [SSH](docs/ssh.md)
- [Docker, Compose, Podman, Kubernetes](docs/deploy.md)
- [SmartDNS в Compose и Kubernetes](docs/deploy.md#smartdns)
- [Docker Engine, containerd, k3s, k0s, CRI-O](docs/containers.md)
- [Maven, npm, PyPI, Helm, GitHub Releases, APT, …](docs/sources.md)
- [Несколько логинов на одном домене](docs/sources.md#несколько-логинов-на-одном-домене)
- [Выбор SSH-соединения и замеры](docs/ssh.md#выбор-соединения-под-нагрузкой)
- [Сайт и HTTPS-прокси](docs/https.md) · [VLESS с TLS, REALITY и Vision](docs/vless.md) · [Telegram](docs/telegram.md)
- [UDP](docs/udp.md) · [Prometheus](docs/metrics.md) · [Совместимость с FRP](docs/frp.md)
- [Примеры конфигураций · YAML и переменные окружения](examples/configs/README.md)
- [Docker Compose · YAML](examples/compose.yaml) · [Docker Compose · ENV](examples/compose-env.yaml)
- [Kubernetes · YAML](examples/kubernetes-file.yaml) · [Kubernetes · ENV](examples/kubernetes.yaml)
- [Нагрузочные тесты и замеры памяти](docs/load-test.md)
- [История изменений](CHANGELOG.md) · [Бэклог](BACKLOG.md)
- [Безопасность и проверка подписи релиза](SECURITY.md) · [Участие в разработке](CONTRIBUTING.md)

---

Код Retriever распространяется по [лицензии Apache 2.0](LICENSE).

[Авторы фотографий и лицензии](assets/credits.md)
