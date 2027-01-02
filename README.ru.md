# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

[![CI](https://github.com/nikoano/retriever/actions/workflows/build.yml/badge.svg)](https://github.com/nikoano/retriever/actions/workflows/build.yml)
[![Релиз](https://img.shields.io/github/v/release/nikoano/retriever)](https://github.com/nikoano/retriever/releases/latest)
[![Лицензия](https://img.shields.io/github/license/nikoano/retriever)](LICENSE)
[![Размер образа (linux/amd64)](https://img.shields.io/endpoint?url=https%3A%2F%2Fgithub.com%2Fnikoano%2Fretriever%2Freleases%2Flatest%2Fdownload%2Fimage-size.json)](https://github.com/nikoano/retriever/pkgs/container/retriever)

<img src="assets/retriever.gif" align="right" width="400" alt="21 фотография собак. На первом кадре лабрадор-ретривер">

**Retriever** — сетевой инструмент с открытым исходным кодом. В одном процессе можно запустить прокси SOCKS5, HTTP и HTTPS, VLESS, SSH-туннели, SmartDNS и зеркало образов и пакетов. Для выхода через VPS достаточно обычного [OpenSSH](#прокси-через-существующий-сервер-ssh). Устанавливать Retriever на VPS в этом случае не требуется.

Приложения для Windows, Linux, macOS, Android и iOS поддерживают VPN и локальный прокси. На сервере Retriever работает как служба Linux, отдельный процесс или контейнер в Docker, Podman или Kubernetes. Для настройки доступны графический и терминальный интерфейсы, мастер, YAML и переменные окружения. Через Telegram можно проверить маршруты и временно изменить настройки.

<br clear="right">

[Установка](#установка) · [Быстрый старт](#быстрый-старт) · [Прокси и VPN](#прокси-и-vpn) · [Зеркала](#зеркала-репозиториев) · [Инструменты](#настройка-инструментов-разработки) · [Управление](#управление-и-мониторинг) · [Архитектура](#как-устроен-retriever) · [Сравнение](#сравнение-с-другими-решениями) · [Справочник](#справочник-и-разработка)

<p align="center">
	<a href="assets/screenshots/ru/desktop-stats.webp"><img src="assets/screenshots/ru/desktop-stats.webp" width="720" alt="Retriever Desktop в Linux. Трафик за минуту и активные подключения по входам"></a>
</p>

<details>
<summary><strong>Другие интерфейсы · Desktop, Android, CLI, TUI, веб-панель и Telegram</strong></summary>

**[Desktop](desktop/README.md)** · Обзор, профили и мастер настройки

<p align="center">
	<a href="assets/screenshots/ru/desktop-home.webp"><img src="assets/screenshots/ru/desktop-home.webp" width="720" alt="Обзор Desktop. Входы SOCKS5, HTTP и зеркала, выбранный выход"></a>
</p>

<p align="center">
	<a href="assets/screenshots/ru/desktop-profiles.webp"><img src="assets/screenshots/ru/desktop-profiles.webp" width="48%" alt="Сохранённые профили Desktop и импорт подключений"></a>
	<a href="assets/screenshots/ru/desktop-wizard.webp"><img src="assets/screenshots/ru/desktop-wizard.webp" width="48%" alt="Мастер Desktop с шаблонами подключений"></a>
</p>

**[Android](android/README.md)** · Локальный прокси и выбор приложений для VPN

<p align="center">
	<a href="assets/screenshots/ru/android-home.webp"><img src="assets/screenshots/ru/android-home.webp" width="240" alt="Локальный прокси на Android и счётчики трафика за сеанс"></a>
	<a href="assets/screenshots/ru/android-apps.webp"><img src="assets/screenshots/ru/android-apps.webp" width="240" alt="Выбор приложений Android для маршрутизации через VPN"></a>
</p>

**CLI** · Версия, проверка конфигурации и портов

<p align="center">
	<a href="assets/screenshots/ru/cli.webp"><img src="assets/screenshots/ru/cli.webp" width="720" alt="Вывод CLI с версией, результатами проверки конфигурации и состоянием портов"></a>
</p>

**[TUI](docs/install.md#терминальный-интерфейс)** · Главное меню и статистика в реальном времени

<p align="center">
	<a href="assets/screenshots/ru/tui-menu.webp"><img src="assets/screenshots/ru/tui-menu.webp" width="720" alt="Меню терминала с настройками, диагностикой и управлением службой"></a>
</p>

<p align="center">
	<a href="assets/screenshots/ru/tui-stats.webp"><img src="assets/screenshots/ru/tui-stats.webp" width="720" alt="Графики трафика, подключений, нагрузки на процессор и памяти в терминале"></a>
</p>

**Веб-панель** · Трафик и подключения

<p align="center">
	<a href="assets/screenshots/ru/web.webp"><img src="assets/screenshots/ru/web.webp" width="720" alt="График трафика и состояние входов и выходов на веб-панели"></a>
</p>

**[Telegram](docs/telegram.md)** · Превью главного меню и отчёта Hub на тестовых данных

<p align="center">
	<a href="assets/screenshots/ru/bot-menu.webp"><img src="assets/screenshots/ru/bot-menu.webp" width="320" alt="Превью главного меню бота Telegram со статистикой подключений и кнопками управления"></a>
	<a href="assets/screenshots/ru/bot-instances.webp"><img src="assets/screenshots/ru/bot-instances.webp" width="320" alt="Превью ответа бота Telegram со статистикой Hub и отчётами двух агентов"></a>
</p>

</details>

## Установка

[Приложения](#приложения) · [Служба Linux](#служба-linux) · [Бинарник](#бинарник-linux-без-установки) · [Docker и Podman](#docker-и-podman) · [Compose](#docker-compose) · [Kubernetes](#kubernetes) · [Исходники](#сборка-из-исходников)

### Приложения

Прямые ссылки ведут на файлы последнего выпуска. Для [проверки подписи](SECURITY.md#проверка-выпуска) нужны тег и имя файла из [GitHub Releases](https://github.com/nikoano/retriever/releases).

| Платформа | Скачать или собрать | Условия для VPN |
|---|---|---|
| Windows x64 | [MSI](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-windows-amd64.msi) · [Portable EXE](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-windows-amd64-portable.exe) | Права администратора и отдельная [библиотека Wintun](desktop/README.md#требования-и-восстановление) |
| Linux amd64 | [DEB](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.deb) · [RPM](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.rpm) · [AppImage](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.AppImage) | [TUN, IPv6, iproute2, nftables и права на управление сетью](desktop/README.md#требования-и-восстановление) |
| Linux arm64 | [DEB](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.deb) · [RPM](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.rpm) · [AppImage](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.AppImage) | Те же требования, что и на amd64 |
| macOS Intel и Apple Silicon | [Сборка](desktop/README.md#проверки-и-сборка) · [DMG в выпусках со сборкой для Mac](https://github.com/nikoano/retriever/releases) | macOS 12+ и [отдельная сборка с Developer ID](desktop/README.md#vpn-для-macos). В обычном DMG нет расширения VPN |
| Android 10+, ARM64 и x86-64 | [APK](https://github.com/nikoano/retriever/releases/latest/download/retriever-android.apk) | Системное разрешение на VPN. Для обновления поверх старой версии нужен [тот же ключ подписи](android/README.md#установка-и-обновление) |
| iOS и iPadOS 16+ | [Сборка в Xcode](ios/README.md#сборка-и-подпись) | Нужна подпись приложения и расширения VPN. Готового IPA нет |

Для [Desktop](desktop/README.md#установка) на Linux нужны X11 или XWayland и драйвер Vulkan. Для сохранения профилей требуется разблокированное хранилище Secret Service.

### Служба Linux

В Linux amd64 и arm64 с systemd или OpenRC доступны два варианта [установки](docs/install.md). Обе команды запускают [скрипт](https://github.com/nikoano/retriever/releases/latest/download/install.sh) от root. Установщик сверяет SHA-256 бинарника, а при наличии Cosign 3 ещё и его подпись. [Подпись самого скрипта](SECURITY.md#проверка-выпуска) можно проверить отдельно до запуска.

**Установка одной командой.** Если файла `/etc/retriever/config.yaml` ещё нет, служба запускает SOCKS5 на `127.0.0.1:1080` с прямым выходом в интернет. Прокси доступен всем локальным пользователям.

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install
```

**Установка с мастером.** В терминале с TTY [мастер](docs/install.md#терминальный-интерфейс) настраивает службу до первого запуска.

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install -i
```

Если имя `retr` свободно, установщик создаёт короткую ссылку. Если оно занято, в командах вместо `retr` используется `/usr/local/bin/retriever`.

### Бинарник Linux без установки

В одном каталоге нужны бинарник ([amd64](https://github.com/nikoano/retriever/releases/latest/download/retriever-linux-amd64) · [arm64](https://github.com/nikoano/retriever/releases/latest/download/retriever-linux-arm64)) и [SHA256SUMS](https://github.com/nikoano/retriever/releases/latest/download/SHA256SUMS) из одного выпуска. В примере для amd64 локальный SOCKS5 работает до нажатия Ctrl+C. Для arm64 достаточно изменить имя в `bin`.

```sh
bin=retriever-linux-amd64
grep "  $bin$" SHA256SUMS | sha256sum -c - &&
  chmod +x "$bin" &&
  RETR_SOCKS__LISTEN=127.0.0.1:1080 RETR_UPSTREAMS='[{type: direct}]' "./$bin" run
```

### Docker и Podman

Пример для Bash запрашивает отдельный пароль и запускает зеркало на `127.0.0.1:8080`. Для [Podman](docs/deploy.md#docker-и-podman) достаточно заменить `docker` на `podman`. Для постоянного развёртывания лучше закрепить [проверенный digest](SECURITY.md#проверка-выпуска) образа.

```bash
(
  read -rs -p 'Mirror password: ' RETR_MIRROR__AUTH__PASSWORD
  export RETR_MIRROR__AUTH__PASSWORD
  docker run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
    -e RETR_MIRROR__AUTH__PASSWORD -e RETR_MIRROR__LISTEN=0.0.0.0:8080 \
    -e RETR_MIRROR__PUBLIC_URL=http://127.0.0.1:8080 -e RETR_UPSTREAMS='[{type: direct}]' \
    ghcr.io/nikoano/retriever:latest run
)
```

### Docker Compose

Команды Bash из корня репозитория запускают зеркало на `127.0.0.1:8080` с настройками [из окружения](examples/compose-env.yaml). Для варианта [с отдельным YAML](examples/compose.yaml) используется `-f examples/compose.yaml`.

```bash
(
  read -rs -p 'Mirror password: ' MIRROR_PASSWORD
  export MIRROR_PASSWORD
  docker compose -f examples/compose-env.yaml up -d
)
```

### Kubernetes

Для [развёртывания зеркала](docs/deploy.md#kubernetes) в текущем пространстве имён нужны Secret `retriever-auth` с ключом `password` и TLS Secret `retriever-tls`. В [манифесте](examples/kubernetes.yaml) вместо `mirror.example.com` указывается домен сертификата. Команды выполняются из корня репозитория.

```sh
kubectl apply -f examples/kubernetes.yaml
kubectl rollout status deployment/retriever
```

Трафик поступает на порт 443 Service `retriever` с сохранением TLS до пода. [Настройка загрузки образов на узлах](docs/containers.md) выполняется отдельно.

### Сборка из исходников

Для сборки CLI на Linux нужны rustup, компилятор C и CMake. Версия Rust закреплена в [rust-toolchain.toml](rust-toolchain.toml). Из корня репозитория можно собрать бинарник и запустить SOCKS5 на свободном порту `127.0.0.1:1080`. После остановки процесса собранную версию можно установить как службу командой `sudo ./target/release/retriever install`.

```sh
cargo build --release --locked
./target/release/retriever check -c examples/configs/socks.yaml
./target/release/retriever run -c examples/configs/socks.yaml
```

## Быстрый старт

[SOCKS5](#локальный-socks5) · [SSH](#прокси-через-существующий-сервер-ssh) · [VPN](#vpn-на-компьютере-и-телефоне) · [Зеркало](#зеркало-docker-и-пакетов) · [HTTPS-прокси](#собственный-https-прокси) · [SmartDNS](#smartdns)

В командах для Linux бинарник `retriever` доступен в `PATH`, а в окружении нет настроек `RETR_*` от других запусков. Для примеров из `examples/` рабочий каталог — корень репозитория.

### Локальный SOCKS5

Следующая команда проверяет SOCKS5 на `127.0.0.1:1080` и возвращает страницу Example Domain. В начальной конфигурации **выход прямой**, поэтому сайт видит обычный внешний IP этой машины.

```sh
curl -fsS --proxy socks5h://127.0.0.1:1080 https://example.com/
```

### Прокси через существующий сервер SSH

Для учётной записи на сервере нужны вход по ключу и TCP forwarding до нужных адресов. Ключ хоста сверяется с доверенным источником.

**[Desktop](desktop/README.md#первый-прокси-через-ssh).** В разделе **Мастер → Прокси через SSH** задаются сервер, пользователь и ключ или SSH Agent. После проверки и запуска профиля доступны SOCKS5 на порту 1080 и HTTP на 3128.

**[Linux CLI](docs/ssh.md).** Для запуска от имени текущего пользователя нужны ключ в SSH Agent и проверенная запись в `~/.ssh/known_hosts`. В файле `ssh.yaml` вместо `ssh.example.org` и `alice` указываются адрес сервера и логин. Если порт 1080 уже занят службой, для этого процесса нужен другой свободный порт.

```yaml
socks:
  listen: 127.0.0.1:1080
http:
  listen: 127.0.0.1:3128
upstreams:
  - type: ssh
    host: ssh.example.org
    username: alice
    agent: true
```

```sh
retriever check -c ssh.yaml && retriever run -c ssh.yaml
```

Для проверки в обоих вариантах подходит один и тот же запрос через HTTP-прокси из другого терминала. При недоступности сервера запрос завершится ошибкой, прямого выхода в этом профиле нет.

```sh
curl -fsS --proxy http://127.0.0.1:3128 https://example.com/
```

### VPN на компьютере и телефоне

**[Windows и Linux](desktop/README.md#vpn-для-linux-и-windows).** Для профиля SSH выше сначала останавливаются локальные службы Desktop. В разделе **Настройки → Системная сеть → Режим VPN** основным входом служит `socks`. После сохранения и запуска VPN страницу `https://example.com/` можно открыть в браузере без настройки прокси. В маршрутах VPN запрещён `direct`, в том числе в резерве.

**[Android](android/README.md) и [iOS](ios/README.md).** В разделе «Добавить подключение» доступны QR-код, ссылка и YAML. После сохранения кнопка «Проверить выход» отправляет запрос через сервер. При первом подключении система запрашивает разрешение на VPN. Для отдельного приложения можно запустить локальный прокси.

[Перенос из Desktop](desktop/README.md#перенос-подключений) доступен через **Профили → Поделиться**. **Ссылка и QR-код содержат учётные данные в открытом виде.** Профиль с SSH Agent из примера не переносится. Для SSH на телефоне нужны встроенный незашифрованный ключ и `serverHostKey`.

### Зеркало Docker и пакетов

Если зеркало уже работает в Docker, Podman или Compose, достаточно проверки через `curl` ниже. Для запуска без контейнера нужен свободный порт 8080. Пример для Bash запрашивает пароль и запускает зеркало до нажатия Ctrl+C.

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

В другом терминале `curl` запрашивает тот же пароль. Первый запрос проверяет доступ к API реестра, второй загружает метаданные пакета из npm.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
```

### Собственный HTTPS-прокси

Для [HTTPS-прокси](examples/configs/proxy-acme.yaml) нужен домен, который указывает на сервер. TCP 443 должен вести прямо к Retriever для автоматической выдачи сертификата. Процессу нужны права на порт и запись в постоянный каталог `./acme`. В примере Bash вместо `proxy.example.org` указывается свой домен.

```bash
(
  export PROXY_DOMAIN=proxy.example.org
  read -rs -p 'Proxy password: ' PROXY_PASSWORD
  export PROXY_PASSWORD
  retriever run -c examples/configs/proxy-acme.yaml
)
```

После выдачи сертификата следующая команда на клиенте запрашивает пароль и загружает страницу через прокси. На том же порту можно разместить [встроенный сайт или свои статические файлы](docs/https.md).

```sh
curl -fsS --proxy https://proxy.example.org:443 --proxy-user proxy https://example.com/
```

### SmartDNS

[SmartDNS](docs/smart-dns.md) позволяет направить через VPS только выбранные сайты. Для этого примера нужны домен с публичной A-записью, свободные TCP 443 и 853, права на оба порта и запись в `./acme`. Для выдачи сертификата TCP 443 должен вести прямо к Retriever. Если HTTPS-прокси уже использует этот порт, обе службы можно запустить [в одном процессе](docs/configuration.md#общий-порт-tls) на разных доменах.

В `dns.yaml` заменяются домен, публичный IP сервера `203.0.113.10` и внешний адрес клиента `198.51.100.5`. **DNS и пересылка по имени сайта (SNI) работают без пароля.** У каждого сервиса свой список разрешённых IP.

```yaml
smartDns:
  domain: dns.example.com
  publicIp: 203.0.113.10
  tls: {mode: auto, directory: ./acme}
  access: {allow: [198.51.100.5]}
  sni:
    access: {allow: [198.51.100.5]}
  rules:
    proxy:
      domains: [example.org]
upstreams:
  - type: direct
```

```sh
retriever check -c dns.yaml && retriever run -c dns.yaml
```

После выдачи сертификата на Android в поле «Частный DNS» указывается только имя `dns.example.com` (DoT). Для DoH адрес — `https://dns.example.com/dns-query`. С разрешённого адреса запрос через [`dig`](https://bind9.readthedocs.io/en/latest/manpages.html#cmdoption-dig-arg-tls) возвращает IP сервера для `example.org`, а для остальных доменов сохраняются обычные ответы.

```sh
dig @dns.example.com -p 853 +tls +tls-ca +tls-hostname=dns.example.com +short example.org A
```

## Прокси и VPN

### Подключение приложений

Для браузера с ручными настройками в примере SSH подходят SOCKS5 `127.0.0.1:1080` с разрешением имён через прокси или HTTP `127.0.0.1:3128`. [Системный прокси Desktop](desktop/README.md#системный-прокси-и-dns) использует первый локальный вход HTTP или `mixed` без TLS и авторизации. Настройка действует на приложения, которые учитывают системный прокси.

Следующие команды используют прокси только на время выполнения.

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
https_proxy=http://127.0.0.1:3128 wget -O - https://example.com/
git -c http.proxy=http://127.0.0.1:3128 ls-remote https://github.com/nikoano/retriever.git HEAD
```

### Выбор маршрута

| Задача | Как это работает |
|---|---|
| SOCKS5 и HTTP на одном порту | Вход [`mixed`](examples/configs/multi-mixed.yaml) принимает оба протокола с общими настройками доступа. Для HTTPS через HTTP используется CONNECT. |
| Несколько доменов на одном TCP 443 | [Пример на пять имён](examples/configs/shared-sni.yaml) объединяет два входа Telegram WEB, HTTPS-прокси, зеркало и SmartDNS. Retriever выбирает вход по SNI. |
| Отдельные порты для разных серверов | В [примере с четырьмя SSH-серверами](examples/configs/multi-ssh.yaml) порты 1081–1084 привязаны к своим выходам. На порту 1085 при ошибке подключения Retriever пробует следующий сервер. |
| Доступ к одному TCP-сервису | [Прямой туннель](examples/configs/ssh-tunnel.yaml) открывает локальный порт для удалённой службы. [Обратный](examples/configs/ssh-reverse.yaml) открывает порт на SSH-сервере для локальной службы. |
| [VLESS](docs/vless.md) | Клиент и сервер используют один секретный UUID и один режим — TLS или REALITY поверх TCP. Для Vision с обеих сторон нужен `flow: xtls-rprx-vision`. |
| [Раздельное туннелирование](desktop/README.md#раздельное-туннелирование) | В Windows и Linux можно включить VPN только для выбранных приложений, доменов и подсетей либо исключить их. Kill Switch блокирует непредусмотренный обход VPN. |
| [Правила SmartDNS](docs/routing.md) | Маршрут зависит от домена, подсети или страны IP. Для выбранных сайтов Retriever пересылает TLS на TCP 443 по имени из SNI. |

В [режиме VPN в Desktop](docs/tun.md) для обычного [UDP](docs/udp.md), включая QUIC, первым выходом должен быть SOCKS5 с UDP ASSOCIATE без `httpsRelay`. Через SSH, HTTP(S) и VLESS такие пакеты не проходят. В Desktop параметры подключения обновляются по [HTTPS-подписке](desktop/README.md#подписки).

## Зеркала репозиториев

В примерах общий адрес зеркала — `https://mirror.example.com`. Для удалённого доступа нужен [домен с доверенным сертификатом](docs/configuration.md#зеркало-и-tls). В `mirror.publicUrl` указывается внешний HTTPS-адрес без пути и завершающего слеша. Общий адрес работает только на чтение. По умолчанию для входа подходят логин `reader` и пароль зеркала.

Для запуска [зеркала с автоматическим TLS](examples/configs/mirror-acme.yaml) домен должен указывать на сервер, а TCP 443 — вести прямо к Retriever. Процессу нужны права на порт и запись в постоянный каталог `./acme`. В примере Bash из корня репозитория вместо `mirror.example.com` указывается свой домен. Если HTTPS-зеркало уже работает, этот шаг можно пропустить.

```bash
(
  export MIRROR_DOMAIN=mirror.example.com
  read -rs -p 'Mirror password: ' MIRROR_PASSWORD
  export MIRROR_PASSWORD
  retriever run -c examples/configs/mirror-acme.yaml
)
```

### Контейнерные образы

В [Docker](docs/containers.md#docker-engine) после адреса зеркала указывается исходный реестр — `docker.io`, `quay.io`, `ghcr.io` или `registry.k8s.io`. Команда `login` проверяет пароль, а `pull` — загрузку образа.

```sh
docker login mirror.example.com --username reader
docker pull mirror.example.com/docker.io/library/alpine:3.22
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

То же полное имя подходит для поля `image` в Compose и для `FROM` в Dockerfile. В [BuildKit](https://docs.docker.com/build/buildkit/configure/#registry-mirror) зеркало можно задать и на уровне сборщика. В [Podman](docs/containers.md#podman-и-cri-o) используются `podman login` и `podman pull`. Для CRI-O отдельно настраиваются `registries.conf` и доступ к учётным данным.

### Загрузка образов в Kubernetes

**С явным адресом зеркала** достаточно указать полное имя образа и [Secret для входа](https://kubernetes.io/docs/tasks/configure-pod-container/pull-image-private-registry/) в том же пространстве имён, что и Pod. В примере `retriever-login` содержит данные для `mirror.example.com`. Фрагмент относится к PodSpec.

```yaml
imagePullSecrets:
  - name: retriever-login
containers:
  - name: app
    image: mirror.example.com/docker.io/library/alpine:3.22
    imagePullPolicy: Always
    command: ["sleep", "3600"]
```

**Чтобы сохранить имена образов в манифестах**, зеркало и авторизацию можно настроить на каждом узле, где запускаются приложения. В запросах к Retriever containerd передаёт исходный реестр через параметр `ns`.

| Среда | Где задаётся зеркало |
|---|---|
| [Kubernetes с containerd](docs/containers.md#обычный-kubernetes-с-containerd) | В каталоге CRI `config_path` для каждого реестра свой [hosts.toml](docs/containers.md#содержимое-hoststoml-для-containerd-и-k0s) |
| [k3s](docs/containers.md#k3s) и [RKE2](https://docs.rke2.io/install/private_registry) | Секции `mirrors` и `configs` в `/etc/rancher/k3s/registries.yaml` или `/etc/rancher/rke2/registries.yaml` |
| [k0s](docs/containers.md#k0s-со-встроенным-containerd) | Для встроенного containerd в примере указан каталог `/etc/k0s/containerd.d/certs.d` |
| [MicroK8s 1.23+](https://canonical.com/microk8s/docs/registry-private) | Для Quay — `/var/snap/microk8s/current/args/certs.d/quay.io/hosts.toml` |

При ошибке зеркала узел может обратиться к реестру напрямую. Для [проверки маршрута](docs/containers.md#проверка-маршрута) нужны журналы узла и Retriever. [Helm](docs/sources.md#helm) и [Argo CD](docs/sources.md#argo-cd) загружают через зеркало сами чарты. Образы из манифестов загружают узлы.

### Пакеты и файлы

На одном домене [путь запроса](docs/sources.md#адреса) определяет источник. Например, для npm в пользовательском `.npmrc` пароль зеркала из переменной окружения `MIRROR_PASSWORD` используется как токен только для пути `/npm/`.

```ini
registry=https://mirror.example.com/npm/
//mirror.example.com/npm/:_authToken=${MIRROR_PASSWORD}
```

Для pip в `~/.netrc` с правами `0600` нужна запись `machine mirror.example.com login reader password <пароль>`. В Windows файл называется `_netrc`. После настройки команды показывают версию lodash и скачивают пакет pip в текущий каталог.

```sh
npm view lodash version
python3 -m pip download --index-url https://mirror.example.com/pypi/simple/ --no-deps pip
```

| Клиенты | Путь на зеркале |
|---|---|
| [Maven и Gradle](docs/sources.md#maven-и-gradle) | `/maven/` для Maven Central, `/gradle/` для плагинов, `/gradle-distributions/` для Gradle Wrapper |
| [npm](docs/sources.md#npm-и-pip), pnpm, Yarn, Bun | `/npm/` |
| [pip](docs/sources.md#npm-и-pip), uv | `/pypi/simple/` |
| [Cargo и Go](docs/sources.md#cargo-и-go) | `/cargo/` для разреженного индекса, `/go/` для `GOPROXY` |
| [NuGet, RubyGems, Bundler, Composer](docs/sources.md#nuget-rubygems-и-composer) | `/nuget/v3/index.json`, `/gems/` для RubyGems и Bundler, `/composer/` |
| [Debian, Ubuntu, Alpine, Fedora](docs/sources.md#системные-репозитории) | `/debian/`, `/ubuntu/`, `/alpine/`, `/rpm/` с сохранением проверки подписей |
| [GitHub Releases](docs/sources.md#github-releases-и-фиксированные-источники) | В ссылке на файл релиза меняется только домен `github.com` на `mirror.example.com` |

Прямые ссылки в файлах блокировки зависимостей, Git-зависимости и загрузки из скриптов установки могут [обходить зеркало](docs/sources.md#ограничения).

### Приватные репозитории и публикация

Для [выделенного источника](docs/sources.md#выделенные-источники-и-публикация) в `mirror.sources` указывается либо `host`, либо `port`. В обоих случаях Retriever сам принимает HTTPS и подключается к источнику по HTTPS. Для отдельных имён нужен режим `manual` с сертификатом на все имена. Для источника в частной сети в `allowedIps` указываются разрешённые подсети.

- `anonymous` — источник получает запрос без учётных данных. Проверка пароля зеркала зависит от `mirror.auth`.
- `service` — все владельцы пароля зеркала могут читать с правами сервисной учётной записи.
- `passthrough` — Retriever передаёт источнику учётные данные клиента. Пароль зеркала здесь не проверяется.

[Публикация](docs/sources.md#публикация) по умолчанию выключена. Для записи нужны `passthrough`, `push: true` и права на стороне источника. Поддерживаются [Docker и Helm OCI](docs/containers.md#вход-под-своей-учётной-записью-и-публикация), Maven, Gradle, npm, PyPI, Cargo, NuGet и RubyGems. Артефакты хранятся во внешнем репозитории.

### Дисковый кеш

По умолчанию Retriever передаёт файлы потоком без записи на диск. Для повторных загрузок с общего адреса в корень YAML можно добавить [кеш](docs/configuration.md#дисковый-кеш) с ограничением по размеру, сроку хранения или обоим параметрам.

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

В кеше остаются только полностью загруженные файлы, для которых разрешено кеширование. При промахе нужен доступ к источнику. Выделенные источники с `host` или `port` всегда обходят кеш.

## Настройка инструментов разработки

[Окружение в Desktop](desktop/README.md#окружение) и [`retr env` в Linux](docs/install.md#терминальный-интерфейс) настраивают 16 инструментов. Для готового зеркала или прокси достаточно адреса и, при необходимости, учётных данных. Запускать локальную службу или Hub не требуется.

1. В Desktop кнопка «Обнаружить» находит программу и её конфигурацию. Команда `retr env` запускается без `sudo` от имени владельца настроек.
2. Адрес можно ввести вручную, взять из профиля или получить из [каталога Hub](desktop/README.md#каталог-hub) по токену чтения. Для Maven, например, достаточно адреса `https://mirror.example.com` и учётных данных зеркала.
3. Перед записью мастер показывает текущие и предлагаемые значения. Замены требуют подтверждения. При откате последней записи поля, изменённые вручную, пропускаются.

| Инструмент | Зеркало | Прокси |
|---|---|---|
| Docker CLI | — | HTTP(S), SOCKS5 для `RUN` и контейнеров |
| Git | — | HTTP(S), SOCKS5 |
| Maven | Maven Central | HTTP |
| Gradle | Maven Central, Gradle Plugin Portal | HTTP, SOCKS5 |
| npm, pnpm, Yarn 2+ | npm | HTTP(S) |
| Bun | npm | — |
| pip | PyPI | HTTP(S), SOCKS5 |
| uv | PyPI | — |
| Cargo | crates.io | HTTP(S) |
| Go | `GOPROXY` | — |
| NuGet | nuget.org | HTTP |
| Composer | Packagist | — |
| RubyGems | RubyGems.org | HTTP(S) |
| Bundler | RubyGems.org | — |

Для `docker pull` и `FROM` зеркало задаётся отдельно на стороне Docker Engine или BuildKit. [Шаблоны](desktop/README.md#шаблоны) для них, Kubernetes и других систем можно сохранить в файл. Мастер не применяет настройки на серверах.

**Хранение паролей.** Desktop шифрует свои резервные копии. В Linux `retr env` хранит формы и копии без шифрования в `$XDG_CONFIG_HOME/retriever/environment.json` (по умолчанию `~/.config/retriever/environment.json`, права `0600`). В файлах самих инструментов пароли также могут храниться открыто.

## Управление и мониторинг

В [Desktop](desktop/README.md#статистика) статистика профиля видна прямо в приложении. В Linux команда [`retr tui`](docs/install.md#терминальный-интерфейс) открывает управление службами, журнал, статистику и диагностику без зависимости от Telegram. В `retr setup` доступны мастер YAML и временное применение с автооткатом. Для точечной правки в мастере есть `$EDITOR`. При пересборке YAML из формы комментарии теряются.

### Проверка конфигурации и связи

Для локального `config.yaml` команды решают три разные задачи. `check` проверяет настройки и ключи без сетевых запросов, `doctor` делает HTTPS-запрос через каждый выход, `health` проверяет входы уже работающего экземпляра.

```sh
retriever check -c config.yaml
retriever doctor -c config.yaml
retriever health -c config.yaml
```

Для [службы Linux](docs/install.md) файл `/etc/retriever/config.yaml` проверяется с правами и из рабочего каталога службы. При подстановках из окружения нужны те же переменные, что и при запуске.

```sh
sudo -u retriever sh -c 'cd /var/lib/retriever/config && retriever check -c /etc/retriever/config.yaml' &&
  sudo retr restart
sudo retr status
sudo retr logs
```

`retr update --check` проверяет версию без установки. Для обычного `sudo retr update` нужен Cosign 3. Источник и маршрут задаются в `updates`.

Команда `sudo retr update` обновляет все экземпляры. Для обновления без GitHub доступны [локальный файл или зеркало](docs/install.md#выбор-источника-обновления). `sudo retr uninstall` удаляет службу с сохранением данных. Флаг `--purge` удаляет также настройки и рабочие каталоги зарегистрированных экземпляров.

### Панель, метрики и Telegram

[Панель](docs/dashboard.md) и [Prometheus](docs/metrics.md) включаются независимо. Следующий фрагмент добавляется в корень YAML. Без авторизации статистика доступна всем локальным пользователям.

```yaml
dashboard:
  listen: 127.0.0.1:9091
metrics:
  listen: 127.0.0.1:9090
```

- Графики доступны на `http://127.0.0.1:9091/stats`, JSON — на `/stats.json` того же порта. История хранится в памяти. Метрики доступны на `http://127.0.0.1:9090/metrics`.
- Экспериментальный [Telegram WEB](docs/configuration.md#telegram-web) принимает HTTPS на отдельном адресе и подключается к ЦОДам Telegram через выбранные выходы.
- [Telegram-бот](docs/telegram.md) работает без входящего порта. В личном чате `/menu` открывает диагностику, статистику и мастер. Перед временным применением настроек Doctor проверяет маршруты. Возможен автооткат через пять минут. **Экспорт YAML в Telegram включает все секреты.**
- [Hub](docs/management.md) собирает отчёты нескольких экземпляров по HTTPS. У каждого агента свой токен и роль. По умолчанию доступен только мониторинг. Дополнительные права открывают команды в Telegram и в терминале Hub. Веб-панель остаётся доступной только для чтения. При потере связи с Hub агенты продолжают работать.

## Как устроен Retriever

Сервер и приложения используют общее ядро на Rust. Вход принимает запрос от клиента, выход устанавливает соединение с целью. Например, браузер и Maven могут использовать один [пул соединений SSH](docs/ssh.md#пул-соединений), а локальная служба — отдельный маршрут.

```text
Browser ── SOCKS5 ─┐
                   ├── SSH ── OpenSSH ── Internet
Maven ──── Mirror ─┘
App ────── HTTP ────── direct ────────── Internet
```

- **Маршруты.** `via: [a, b]` задаёт порядок попыток. В [каскаде из двух узлов](docs/topology.md) первый узел использует второй в качестве выхода. Каждый TCP-поток через SSH занимает один канал. По мере роста нагрузки пул открывает дополнительные соединения.
- **[DNS](docs/configuration.md#dns).** В режиме `auto` зеркало использует системный DNS при прямом выходе и DoH через остальные выходы. Источники с непустым `allowedIps` используют системный DNS при любом выходе. Обычный прокси может передать имя удалённому серверу.
- **[HTTPS Relay](docs/configuration.md#httpsrelay)** использует CONNECT на промежуточном HTTPS-прокси. Для [TURN Relay](docs/configuration.md#turnrelay) нужны доступ к TURN-серверу и второй экземпляр Retriever на стороне назначения. Одной ссылки на встречу недостаточно.
- **Хранение и нагрузка.** Один процесс обслуживает одно зеркало и один SmartDNS, а также несколько прокси и туннелей. Зеркало передаёт файлы потоком. Для кеша можно ограничить объём и срок хранения. [Нагрузочные тесты](docs/load-test.md) показывают скорость, задержки и расход памяти для конкретных версий и условий.

## Сравнение с другими решениями

| Прокси и VPN | Когда подходит |
|---|---|
| [Retriever](docs/vless.md) | Для каждого порта можно задать порядок выходов в `via`. VLESS работает по TCP с TLS или REALITY, в обоих режимах доступен Vision. |
| [sing-box](https://sing-box.sagernet.org/en/docs/configuration/outbound/hysteria2/) | Нужен клиент для существующего сервера Hysteria2. |
| [Xray-core](https://xtls.github.io/en/config/transport.html) | Для подключения к серверу нужен XHTTP, WebSocket или gRPC. |
| [Mihomo](https://wiki.metacubex.one/en/config/proxy-groups/url-test/) | Группа `url-test` выбирает прокси по задержке при запросе к заданному URL. |

| Туннели | Когда подходит |
|---|---|
| [Retriever](docs/ssh.md) | Прокси, зеркало и TCP-туннели используют общий пул соединений с уже настроенным сервером OpenSSH. |
| [OpenSSH](https://man.openbsd.org/ssh.1) | Для разового проброса порта достаточно `ssh -L` или `ssh -R`, для локального SOCKS-прокси — `ssh -D`. |
| [autossh](https://www.harding.motd.ca/autossh/) | Уже есть команда `ssh`, которую нужно перезапускать при обрыве связи. |
| [FRP](https://gofrp.org/en/docs/examples/vhost-http/) | Локальный веб-сервис публикуется под своим доменом через `frpc` и `frps`. |
| [GOST](https://gost.run/en/concepts/chain/) | Каждое соединение должно пройти через несколько прокси подряд. В Retriever список `via` задаёт порядок попыток. |

| Репозитории | Когда подходит |
|---|---|
| [Retriever](docs/sources.md) | Образы и пакеты поступают из внешних репозиториев потоком. Кеш на диске необязателен. Опубликованные файлы хранятся у источника. |
| [Nexus Repository](https://help.sonatype.com/en/privileges.html) | Для группы собственных и проксируемых репозиториев нужны общие права доступа. |
| [Artifactory](https://docs.jfrog.com/artifactory/docs/virtual-repositories) | Виртуальный репозиторий объединяет локальные и удалённые репозитории одного формата под одним URL. |
| [zot](https://zotregistry.dev/v2.1.23/articles/mirroring/) | Локальный реестр OCI синхронизирует образы с источником по расписанию или при первом запросе. |
| [Distribution](https://distribution.github.io/distribution/about/deploying/) | Собранные образы нужно хранить в своём реестре с поддержкой `docker push`. |

| DNS | Когда подходит |
|---|---|
| [Retriever SmartDNS](docs/smart-dns.md) | Для выбранных доменов DNS возвращает адрес Retriever. На порту TCP 443 сервер пересылает TLS по открытому имени сайта в SNI. |
| [AdGuard Home](https://github.com/AdguardTeam/AdGuardHome) | Во всей сети нужна фильтрация доменов рекламы и трекеров. |
| [dnsmasq](https://thekelleys.org.uk/dnsmasq/doc.html) | Маршрутизатор раздаёт адреса по DHCP и регистрирует имена устройств в локальном DNS. |
| [SmartDNS](https://github.com/smartdns/smartdns/blob/master/ReadMe_en.md) | Отдельный проект SmartDNS сравнивает IP-адреса из ответов нескольких DNS-серверов и выбирает адрес с наименьшей задержкой. |

## Справочник и разработка

[Настройки](docs/configuration.md) применяются в порядке YAML → переменные `RETR_*` → CLI. Каждый следующий уровень переопределяет предыдущий. Например, `RETR_CACHE__MAX_SIZE=2GiB` и `--set cache.maxSize=2GiB` задают одно поле. Команда `retriever generate-schema` выводит [JSON Schema](docs/configuration.md#json-schema) для установленной версии.

- [Все настройки в одном YAML](examples/values.yaml) · [Примеры YAML и ENV](examples/configs/README.md) · [Контейнеры и Kubernetes](docs/deploy.md)
- [Несколько экземпляров Linux](docs/install.md#несколько-экземпляров) · [Служба Windows](desktop/README.md#отдельная-служба-windows) · [Совместимость с FRP](docs/frp.md)
- [Безопасность и проверка выпуска](SECURITY.md) · [Сборка, тесты и участие в разработке](CONTRIBUTING.md) · [Сборка пакетов](packaging/README.md)
- [Лицензия Apache 2.0](LICENSE) · [Авторы фотографий и лицензии](assets/credits.md)
