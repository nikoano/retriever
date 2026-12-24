# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

<img src="assets/retriever.jpg" align="right" width="228" alt="Золотистый ретривер с красным мячом">

**Один бинарник для Linux объединяет SOCKS5, HTTP-прокси, SSH-туннели и зеркало репозиториев для чтения.** Их можно запускать независимо или подключать через общий пул. Для выхода по SSH достаточно обычного OpenSSH.

**По умолчанию образы и пакеты на диск не записываются.** Retriever передаёт их потоком от источника. Для повторных загрузок можно включить дисковый кеш с ограничением по размеру, сроку хранения или обоим параметрам. При промахе кеша нужен доступ к источнику.

<br clear="right">

## Запуск из исходников

Для Linux нужны актуальный стабильный Rust, компилятор C и CMake. Пример запускает локальный SOCKS5 с прямым выходом в интернет.

```sh
cargo build --release --locked
./target/release/retriever generate-config > local.yaml
./target/release/retriever check -c local.yaml
./target/release/retriever run -c local.yaml
```

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

## Запуск зеркала

Выполни команды из корня проекта. Пример рассчитан на контейнер. Для проверки на хосте переопредели адрес, чтобы порт был доступен только локально. Используй отдельный пароль для зеркала.

```sh
export MIRROR_URL=http://127.0.0.1:8080
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
./target/release/retriever run -c examples/mirror.yaml --set mirror.listen=127.0.0.1:8080
```

В другом терминале введи тот же пароль по запросу каждой команды.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
curl -fu reader http://127.0.0.1:8080/pypi/simple/pip/
```

Для удалённых клиентов включи HTTPS. В `mirror.publicUrl` укажи внешний адрес без завершающего слеша. К нему Retriever привяжет ссылки на файлы. По умолчанию зеркало требует пароль. Флаг `--no-auth` отключает проверку только для зеркала. Для npm и PyPI в этом режиме обязательны явные пути.

## Поддерживаемые источники

- Docker Hub, Quay, GHCR, registry.k8s.io
- Maven Central, Gradle Plugin Portal, Gradle Distributions, Helm
- npm, PyPI, Cargo, Go Modules, NuGet, RubyGems, Composer
- Debian, Ubuntu, Alpine Linux, Fedora
- GitHub Releases

Один домен обслуживает разные источники. Выбери источник путём или специальным логином. Для OCI containerd передаёт исходный реестр через `ns`. В Docker укажи реестр в имени образа. Без этих признаков используется Docker Hub. Поддерживаются публичные образы.

```sh
docker login mirror.example.com -u reader
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

## Исходящие подключения

Выходы проверяются по порядку при новом подключении. Доступны прямой выход, SOCKS5, HTTP CONNECT, HTTPS и SSH. Добавляй `direct`, только если прямые подключения допустимы. Зеркало разрешает адреса локально и передаёт проверенный публичный IP выбранному выходу. Для обычного проксирования через SOCKS5 и SSH доступно удалённое разрешение имён.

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

Приоритет настроек от высшего к низшему — CLI, переменные `RETR_`, YAML. Например, `--set cache.maxSize=2GiB` и `RETR_CACHE__MAX_SIZE=2GiB` задают одно поле. Для включённого кеша обязателен хотя бы один лимит. В кеше хранятся только подходящие завершённые загрузки зеркала.

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

## Установка и развёртывание

Команда `sudo ./target/release/retriever install` устанавливает локальный бинарник как службу Linux. После публикации [релиза](https://github.com/nikoano/retriever/releases) установщик сможет скачать файл и проверить его SHA-256. Перед запуском от root проверь содержимое скрипта.

```sh
curl -fsSL https://raw.githubusercontent.com/nikoano/retriever/master/install.sh | sudo sh -s -- install
sudo retr status
sudo retr logs
```

Установщик поддерживает systemd и OpenRC на Linux amd64 и arm64. Основная служба читает `/etc/retriever/config.yaml`. Команда `sudo retr uninstall` сохраняет данные. Команда `sudo retr uninstall --purge` удаляет также данные зарегистрированных экземпляров.

## Инструкции и примеры

Подробные инструкции на русском.

- [CLI, TLS, cache](docs/configuration.md) · [Linux](docs/install.md) · [SSH](docs/ssh.md)
- [Docker, Compose, Podman, Kubernetes](docs/deploy.md)
- [Docker Engine, containerd, k3s, k0s, CRI-O](docs/containers.md)
- [Maven, npm, PyPI, Helm, GitHub Releases, APT, …](docs/sources.md)
- [Client](examples/client.yaml) · [Server](examples/server.yaml) · [Mirror](examples/mirror.yaml) · [Compose](examples/compose.yaml) · [Kubernetes](examples/kubernetes.yaml)

---

Код Retriever распространяется по [лицензии Apache 2.0](LICENSE).

[Golden Retriever with red ball](https://commons.wikimedia.org/wiki/File:Golden_Retriever_with_red_ball.jpg) · Simona65 · Public domain
