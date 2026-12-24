# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

<img src="assets/retriever.gif" align="right" width="400" alt="21 фотография собак. На первом кадре лабрадор-ретривер">

**Один бинарник для Linux объединяет SOCKS5, HTTP-прокси, SSH-туннели и зеркало репозиториев для чтения.** Их можно запускать независимо или подключать через общий пул. Для выхода по SSH достаточно обычного OpenSSH.

**По умолчанию образы и пакеты на диск не записываются.** Retriever передаёт их потоком от источника. Для повторных загрузок можно включить дисковый кеш с ограничением по размеру, сроку хранения или обоим параметрам. При промахе кеша нужен доступ к источнику.

<br clear="right">

## Установка

Для Linux amd64 и arm64 установщик скачивает [последний релиз](https://github.com/nikoano/retriever/releases/latest), сверяет SHA-256 и запускает службу systemd или OpenRC. Перед запуском от root проверь [install.sh](install.sh). Команда доступна после публикации первого релиза.

```sh
curl -fsSL https://raw.githubusercontent.com/nikoano/retriever/master/install.sh | sudo sh -s -- install
```

Установщик создаст короткую команду `retr`, если имя свободно. Для запуска в контейнере см. [Docker, Compose, Podman и Kubernetes](docs/deploy.md).

Для обновления выполни `sudo retr update`. Команда `sudo retr uninstall` сохраняет данные. С флагом `--purge` она удалит также настройки и рабочие каталоги зарегистрированных экземпляров.

## Использование

### Локальный SOCKS5

При первой установке без готовой конфигурации служба слушает `127.0.0.1:1080` и выходит в интернет напрямую. Подключиться может любой локальный пользователь.

```sh
sudo retr status
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

### Проверка зеркала

В Bash запусти отдельный экземпляр зеркала на локальном порту. Задай отдельный пароль. Запущенная служба и её настройки сохранятся. Для остановки зеркала нажми Ctrl+C.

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

В другом терминале введи тот же пароль по запросу каждой команды.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
curl -fu reader http://127.0.0.1:8080/pypi/simple/pip/
```

Для удалённых клиентов включи HTTPS. В `mirror.publicUrl` укажи внешний адрес без завершающего слеша. К нему Retriever привяжет ссылки на файлы. По умолчанию зеркало требует пароль. Флаг `--no-auth` отключает проверку только для зеркала. Для npm и PyPI в этом режиме обязательны явные пути.

### Поддерживаемые источники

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

## Настройка

Настройки основной службы хранятся в `/etc/retriever/config.yaml`. После правок проверь файл и перезапусти службу. В примере ниже уже работают внешний SOCKS5 на порту 1081 и резервный HTTP-прокси на 3129.

```sh
sudo retr check -c /etc/retriever/config.yaml
sudo retr restart
sudo retr logs
```

### Исходящие подключения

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

### Приоритет настроек и кеш

Приоритет настроек от высшего к низшему — CLI, переменные `RETR_`, YAML. Например, `--set cache.maxSize=2GiB` и `RETR_CACHE__MAX_SIZE=2GiB` задают одно поле. Для включённого кеша обязателен хотя бы один лимит. В кеше хранятся только подходящие завершённые загрузки зеркала.

Добавь этот блок в конфигурацию с секцией `mirror`. Кеш работает только для зеркала.

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

## Сборка и установка из исходников

Выполни команды из корня репозитория на Linux. Понадобятся стабильный Rust, компилятор C и CMake. Если служба уже слушает порт 1080, перед запуском укажи другой порт в `local.yaml`.

```sh
cargo build --release --locked
./target/release/retriever generate-config > local.yaml
./target/release/retriever check -c local.yaml
./target/release/retriever run -c local.yaml
```

Для первой установки из собранного бинарника останови процесс в терминале и выполни `sudo ./target/release/retriever install`.

## Инструкции и примеры

Подробные инструкции на русском.

- [CLI, TLS, cache](docs/configuration.md) · [Linux](docs/install.md) · [SSH](docs/ssh.md)
- [Docker, Compose, Podman, Kubernetes](docs/deploy.md)
- [Docker Engine, containerd, k3s, k0s, CRI-O](docs/containers.md)
- [Maven, npm, PyPI, Helm, GitHub Releases, APT, …](docs/sources.md)
- [Client](examples/client.yaml) · [Server](examples/server.yaml) · [Mirror](examples/mirror.yaml)
- [Docker Compose · YAML](examples/compose.yaml) · [Docker Compose · ENV](examples/compose-env.yaml)
- [Kubernetes · YAML](examples/kubernetes-file.yaml) · [Kubernetes · ENV](examples/kubernetes.yaml)
- [История изменений](CHANGELOG.md)

---

Код Retriever распространяется по [лицензии Apache 2.0](LICENSE).

[Авторы фотографий и лицензии](assets/credits.md)
