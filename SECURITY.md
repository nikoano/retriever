# Безопасность Retriever

[English](SECURITY.en.md) · [Русский](SECURITY.md) · [简体中文](SECURITY.zh-CN.md)

## Как сообщить о проблеме

Для конфиденциального отчёта предназначена [форма GitHub Security Advisories](https://github.com/nikoano/retriever/security/advisories/new). Она доступна после включения владельцем репозитория [приватных отчётов](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/configure-vulnerability-reporting/configure-for-a-repository). Если форма недоступна, в публичном issue достаточно попросить о закрытом канале связи без описания уязвимости.

В приватном отчёте полезны версия Retriever, ОС, архитектура, способ установки, затронутый режим, минимальная конфигурация без секретов, ожидаемое и фактическое поведение. Пароли, ключи, токены, заголовки авторизации и ссылки с временными подписями следует удалить из примеров и журналов.

## Проверка выпуска

Для тегов вида `vX.Y.Z` [workflow выпуска](.github/workflows/build.yml) подписывает оба бинарника, `install.sh` и `SHA256SUMS` с помощью [Cosign и GitHub OIDC](https://docs.sigstore.dev/quickstart/quickstart-ci/). Для каждого файла в GitHub Releases публикуется отдельный файл `.sigstore.json`. У образа в GHCR подписан digest общего индекса для amd64 и arm64.

Нужен [Cosign 3](https://docs.sigstore.dev/cosign/system_config/installation/). Пример рассчитан на Linux amd64 после публикации версии 0.3.0. Для другой версии меняется `tag`, для arm64 нужно указать `asset=retriever-linux-arm64`. Важно указать точный тег ожидаемого выпуска. Команды запускаются в отдельном пустом каталоге.

```sh
set -eu
tag=v0.3.0
asset=retriever-linux-amd64
url="https://github.com/nikoano/retriever/releases/download/$tag"
identity="https://github.com/nikoano/retriever/.github/workflows/build.yml@refs/tags/$tag"
issuer=https://token.actions.githubusercontent.com

curl -fSsL "$url/$asset" -o "$asset"
curl -fSsL "$url/$asset.sigstore.json" -o "$asset.sigstore.json"
cosign verify-blob --bundle "$asset.sigstore.json" \
  --certificate-identity "$identity" \
  --certificate-oidc-issuer "$issuer" "$asset"
```

После успешной проверки бинарник можно установить локально командой `chmod +x "$asset" && sudo "./$asset" install`. Чтобы проверить сам скрипт или контрольные суммы, в примере выше вместо имени бинарника нужно указать `asset=install.sh` или `asset=SHA256SUMS`. Скрипт из ветки и файл из конкретного релиза могут различаться.

Образ проверяется в той же оболочке с теми же значениями `identity` и `issuer`.

```sh
image="ghcr.io/nikoano/retriever:${tag#v}"
cosign verify --certificate-identity "$identity" \
  --certificate-oidc-issuer "$issuer" "$image"
```

Для развёртывания лучше закрепить проверенный digest в имени образа. Если подпись, путь workflow или тег не совпадают с ожидаемыми, установку следует остановить.

Начиная с 0.1.2 [установщик](docs/install.md) проверяет SHA-256 скачанного бинарника, а при наличии Cosign в системном `PATH` также требует действительную подпись для точного тега и workflow. Если Cosign отсутствует, установка продолжается с предупреждением и одной проверкой SHA-256. Для проверки самого скрипта до запуска нужна подпись из релиза. При обновлении через `retr update` используется установщик, встроенный в уже установленную версию. Установке локального бинарника и работе Retriever доступ к Sigstore не нужен.

## Границы доступа

- Для зеркала, обычных прокси и SSH нужны раздельные учётные данные. Пользователю обычного прокси доступны адреса, видимые с точки выхода. У зеркала разрешены только настроенные источники.
- Режим `--no-auth` подходит только для зеркала в изолированной сети. Незашифрованные подключения к SOCKS5 и HTTP требуют защищённого сетевого канала.
- [Клиент SSH](docs/ssh.md#проверка-хоста) проверяет ключ сервера по `knownHosts`, `knownHostsContent` или `serverHostKey`. Без этих настроек используется `~/.ssh/known_hosts` пользователя процесса. Списки `known_hosts` с маркерами OpenSSH отклоняются.
- Пользователь службы не должен иметь права изменять файлы `authorizedKeys`, `knownHosts`, конфигурацию или родительские каталоги этих файлов. Закрытые ключи нельзя передавать в аргументах командной строки. Публичный обратный туннель открывает доступ к сервису клиента всем, кто может подключиться к проброшенному порту.
- Доступ к закрытым ключам, каталогу ACME, кешу и конфигурации с паролями следует ограничить пользователем службы и администратором.

- Для [метрик Prometheus](docs/metrics.md) нужен отдельный порт. Вне loopback обязательна собственная пара логина и пароля. Доступ следует ограничить сетью мониторинга, для удалённого сбора нужен TLS.
- При включении [UDP](docs/udp.md) клиент получает доступ к UDP-адресам, достижимым с выбранного выхода. Использовать эту возможность следует только с доверенными клиентами.
