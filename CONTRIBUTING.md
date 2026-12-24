# Участие в разработке Retriever

[English](CONTRIBUTING.en.md) · [Русский](CONTRIBUTING.md) · [简体中文](CONTRIBUTING.zh-CN.md)

## Подготовка

Для сборки на Linux нужны Rust 1.100.1 из [rust-toolchain.toml](rust-toolchain.toml), компилятор C и CMake. Для форматирования и статического анализа нужны компоненты Rust `rustfmt` и `clippy`. Для обычных тестов нужны `ssh-keygen` и `openssl`. На Unix [тест SSH](tests/ssh_config.rs) запускает собственный `ssh-agent` и загружает временный ключ через `ssh-add`. При первой сборке Cargo загружает зависимости из crates.io и закреплённую [ревизию russh](docs/ssh.md#версия-ssh-библиотеки) с GitHub.

Все команды выполняются из корня репозитория.

## Где вносить изменения
В корне Cargo workspace находятся библиотека `retriever_core` (`src/lib.rs`) и Linux CLI (`src/main.rs`). Модуль `src/engine.rs` управляет входами, выходами, статистикой и временными конфигурациями без обязательного Telegram. По умолчанию Cargo собирает только серверный пакет. Нативный [Desktop](desktop/README.md) собирается отдельно. Зависимости и команды упаковки для каждой ОС указаны в [workflow](.github/workflows/build.yml). Проверка покрытия Rust относится к серверу и общей библиотеке. Для Desktop отдельно выполняются тесты и проверка интерфейса под Xvfb на Linux amd64.

В [Android](android/README.md#сборка) служба на Kotlin вызывает Rust через JNI из `android/native`. В [VPN для macOS](desktop/README.md#сборка-с-vpn) системное расширение и код активации находятся в `desktop/apple`. Включённый `build_macos` проверяет расширение отдельно. Без профилей подписи в DMG его нет.

В [iOS и iPadOS](ios/README.md) SwiftUI-приложение и VPN-расширение используют библиотеку `ios/native` через [C-интерфейс](ios/native/Retriever.h). Обработчик пакетов в [desktop/apple](desktop/apple/src/device.rs) общий для macOS и iOS. Разбор мобильных профилей для iOS и Android находится в [src/profile.rs](src/profile.rs).

```sh
cargo build --locked -p retriever-desktop
cargo test --locked -p retriever-desktop
cargo clippy --locked --workspace --all-targets -- -D warnings
```


- `src/main.rs` — команды CLI и запуск сервисов. В `src/config.rs` объединяются и проверяются настройки из YAML, переменных окружения и CLI.
- `src/proxy.rs` — входящие подключения и TLS. За выбор исходящего подключения отвечает `src/net.rs`, за SSH-клиент, сервер и пул соединений — `src/ssh/`.
- `src/mirror.rs` обрабатывает запросы общего зеркала, `src/oci.rs` и `src/packages/` выбирают публичные источники, `src/cache.rs` управляет дисковым кешем. Настройки выделенных источников, пересылка учётных данных и публикация находятся в `src/mirror/`.
- `install.sh` — установка и управление службами. Модуль `src/service.rs` встраивает скрипт в бинарник при сборке, поэтому для проверки изменений через CLI нужна повторная сборка.

При исправлении ошибки стоит добавить тест, который воспроизводит её до правки. Модульные тесты находятся рядом с кодом, интеграционные проверки прокси и зеркала — в `tests/proxy.rs` и `tests/gateway.rs`.

При изменении настроек нужно сверить [документацию](docs/configuration.md), [единый пример](examples/values.yaml) и обе версии затронутого [сценария](examples/configs/README.md) в YAML и `.env`. В примерах используются подстановки переменных окружения для секретов. При изменении поведения обновляется [история изменений](CHANGELOG.md) на всех трёх языках. Для описания выпуска GitHub Actions использует русский файл `CHANGELOG.md`.

## Проверки GitHub Actions

[GitHub Actions](.github/workflows/build.yml) проверяет форматирование, запускает ShellCheck и тесты установщика и выпуска. На раннерах amd64 и arm64 выполняются Clippy, тесты Cargo и сборка с musl. На обеих архитектурах CI собирает образ и [запускает его](tests/deploy.py) с восемью конфигурациями Compose и Kubernetes. Для зеркала проверяются ответы `/v2/` с паролем и без него. Для SmartDNS тест отправляет запросы DoT и DoH и проверяет запись в том. Проверка использует временные сертификаты и не требует доступа к кластеру. На amd64 дополнительно сверяются пары YAML и ENV из `examples/configs`. [Сборку образа](docs/deploy.md#сборка-образа) можно повторить на Linux.

При отправке коммитов в ветку и в pull request сборки macOS пропускаются. Для проверки обеих архитектур без публикации запустите [build.yml](https://github.com/nikoano/retriever/actions/workflows/build.yml) вручную на ветке и включите `build_macos`. Флаг `build_ios` отдельно включает тесты моста, Clippy и сборку приложения с расширением для ARM64 без подписи и публикации.

[Проверка покрытия](tests/coverage.py) учитывает строки Rust в `src`, включая код дочерних процессов CLI. Тестовые модули, зависимости и проверки с `#[ignore]` исключены. На Linux amd64 порог в CI составляет 85%. Итог виден в сводке задания, файл `lcov.info` доступен в артефакте `rust-coverage`.

```sh
rustup component add llvm-tools-preview
python3 -B tests/coverage.py --minimum 85
```

На amd64 [браузерный тест](tests/browser.cjs) проверяет панель и пять калькуляторов в Chromium на трёх языках. Ему нужны Node.js 18+, OpenSSL и отдельное сетевое пространство имён с одним loopback-интерфейсом. Пример запуска с правами на создание пользовательских пространств имён приведён ниже.

```sh
cargo build --locked
tools=$(mktemp -d)
npm install --prefix "$tools" --no-save --ignore-scripts playwright-core@1.66.0
node "$tools/node_modules/playwright-core/cli.js" install chromium --only-shell
NODE_PATH="$tools/node_modules" unshare --net --map-root-user sh -ec '
    ip link set lo up
    node tests/browser.cjs target/debug/retriever
'
```

В CI и раз в неделю `cargo audit` проверяет `Cargo.lock` по базе RustSec. Известная уязвимость блокирует выпуск. Предупреждения о прекращении поддержки видны в журнале. На каждом таком запуске `cargo deny --locked --workspace check licenses` сопоставляет лицензии зависимостей со списком в [deny.toml](deny.toml). Dependabot еженедельно проверяет обновления Cargo и GitHub Actions. На обеих архитектурах CI отдельно запускает тест ACME с Pebble.

Для совместимости с GPUI и AccessKit в Linux используется [локальная ветка zbus](vendor/zbus) на основе 5.19.0 с переносом исправления [RUSTSEC-2026-0724](https://github.com/z-galaxy/zbus/pull/2251). Декодер игнорирует неизвестные поля и биты флагов D-Bus. Код поля 0 остаётся ошибкой. `cargo audit` не проверяет локальные копии пакетов как версии из реестра. Поведение проверяет [тест заголовков](desktop/tests/dbus.rs).

## Локальные проверки

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -B tests/docs.py
```

Автотесты ядра поднимают TURN на loopback с временными ключами. Для независимой [проверки через coturn](tests/turn.py) нужны Linux с поддержкой сетевых пространств имён, OpenSSL и `turnserver` из coturn. Скрипт сверяет UDP, TCP и TLS, отказ при неверных ключах и восстановление после остановки TURN.

```sh
cargo build --locked
python3 -B tests/turn.py --binary target/debug/retriever
```

В приложении, которое встраивает `retriever_core`, доверенный код один раз регистрирует реализацию `meeting::Client` для своей площадки через `meeting::Provider::install`. Адаптеру доступны приглашение его площадки и адрес приёмника. Результат — временный `meeting::Session` для разрешённого адреса или одна из ошибок `meeting::Error`. Не включайте ответы внешних сервисов и ссылки в журналы. Отмена переданного адаптеру `ended` завершает сеанс. Адрес TURN и реквизиты сеанса не записываются в профиль. Пользовательский YAML не загружает код и не определяет адрес службы выдачи.

[Тест встраивания](tests/meeting.rs) проверяет передачу TCP и UDP, истечение доступа и завершение встречи. В нём используются тестовые реализации для обоих вариантов приглашения и TURN на loopback. В штатных сборках этих реализаций нет.

```sh
cargo test --locked --test meeting
```

Для [проверки документации](tests/docs.py) нужны Python 3.11 или новее и `markdown-it-py`. Скрипт сверяет локальные ссылки и язык целевых страниц, якоря, наличие переводов, переключатели языков и примеры кода. В журналах изменений он проверяет текущую версию, порядок всех выпусков, число пунктов и набор инструкций, на которые ссылается каждый раздел. При правках только Markdown в CI запускается [отдельная проверка](.github/workflows/docs.yml). При сборке релиза та же проверка выполняется до публикации.

Для проверки зависимостей нужно установить [cargo-audit](https://github.com/rustsec/rustsec/tree/main/cargo-audit) и [cargo-deny](https://github.com/EmbarkStudios/cargo-deny).

```sh
cargo audit
cargo deny --locked --workspace check licenses
```

В описании изменения полезно указать, какое поведение изменилось, как его воспроизвести и какие проверки прошли. Если часть проверок недоступна, стоит отметить причину.

### Примеры конфигураций

[Проверка примеров](tests/config_examples.py) требует Python 3 с PyYAML и `jsonschema` с поддержкой Draft 2020-12, `ssh-keygen`, `openssl`, `sh`, `bash` и `docker compose`. Скрипт создаёт временные ключи и сертификат, выполняет `retriever check`, сопоставляет каждую пару файлов YAML и `.env` в sh, Bash и Compose. Службы и контейнеры не запускаются. Проверять следует только доверенные файлы, поскольку обе оболочки исполняют содержимое `.env`.

В CI используются системный Python и пакеты `python3-yaml` и `python3-jsonschema`. Скрипт сверяет YAML со [схемой](docs/configuration.md#json-schema), которую выводит `retriever generate-schema`. [Единый пример](examples/values.yaml) проверяется дважды — в исходном виде и после включения дополнительных блоков. В этом файле строки опциональных настроек начинаются с `#` и пробела, пояснения — с `##`. Взаимоисключающие варианты оставляйте во вложенных комментариях.

```sh
cargo build --release --locked
python3 tests/config_examples.py --binary target/release/retriever
```

### Выделенные источники

После сборки CLI выполните проверки OCI, npm и остальных репозиториев в Linux. Нужны Python 3.11 или новее, OpenSSL, npm, утилиты `unshare` и `ip`, а также право создавать пользовательские и сетевые пространства имён. Тесты обращаются к временным HTTPS-серверам через loopback. Публикация в реальные репозитории и рабочие токены не нужны.

```sh
unshare --net --map-root-user sh -ec '
    ip link set lo up
    python3 -B tests/registry.py --binary target/release/retriever
    python3 -B tests/npm_registry.py --binary target/release/retriever
    python3 -B tests/repositories.py --binary target/release/retriever
'
```

### Сборка Windows и Android в Docker

[Руководство по сборке пакетов](packaging/README.md) описывает подготовку ключа Android и экспорт APK, переносного EXE и MSI.

### Проверка выпуска

```sh
python3 tests/release.py
```

[Проверка выпуска](tests/release.py) использует локальные заглушки для Git, GitHub CLI, Docker и Cosign. Она проверяет создание тега, запуск сборки, описание из CHANGELOG, состав файлов, подписи, выбор версии для `latest` и повторы после сбоев.

### Запуск выпуска

До создания тега в выбранной ветке укажите одну версию `X.Y.Z` в `Cargo.toml` и `desktop/Cargo.toml`, обновите `Cargo.lock` и все три версии журнала изменений. В `CHANGELOG.md` нужен ровно один непустой раздел `## X.Y.Z`. При ручном запуске workflow проверяет совпадение версий и наличие раздела перед созданием тега. GitHub Release создаётся автоматически.

По умолчанию описание в GitHub Releases берётся из русского журнала. Чтобы включить все три языка, при ручном запуске Release отметьте `multilingual_notes`. До создания тега скрипт потребует по одному непустому разделу выбранной версии в каждом журнале. Ссылки на инструкции будут вести на файлы из этого тега. Уже опубликованные описания не меняются.

1. В [Actions → Release](https://github.com/nikoano/retriever/actions/workflows/release.yml) нажмите **Run workflow** и выберите ветку. Если нужны пакеты для Mac, отметьте **Собирать macOS (Intel и Apple Silicon)** (`build_macos`). По умолчанию флажок снят. Подтвердите запуск.
2. Задача создаст тег `vX.Y.Z` на коммите, выбранном при запуске. Ссылка на отдельную сборку по тегу появится в **Summary**. Именно там видны результаты тестов, подписи и публикации.
3. При сбое повторите запуск на том же коммите. Если уже создан черновик, сохраните прежнее значение `build_macos`. Если тег указывает на другой коммит, задача остановится без переноса тега. Опубликованные файлы не перезаписываются. Чтобы изменить набор платформ после публикации, выпустите следующую версию.

В выпуск также входит `retriever-android.apk` для ARM64 и x86-64. Версия приложения берётся из корневого `Cargo.toml`. Для установки обновлений поверх прежнего выпуска нужен [постоянный ключ Android](android/README.md#постоянный-ключ-для-github-actions). Если секреты подписи не заданы, сборка использует временный ключ и добавляет предупреждение в описание выпуска. Неполный комплект секретов или ошибка подписи останавливают публикацию.

По умолчанию в выпуск входят 8 пакетов Desktop для Linux и Windows. С двумя DMG для macOS получается 10 пакетов. В этом случае для публикации должны успешно завершиться обе сборки для Mac.

Команда `git push origin vX.Y.Z` для существующего локального тега запускает выпуск без macOS. Оба способа используют [одну сборку по тегу](.github/workflows/build.yml) и [одинаковую проверку подписей](SECURITY.md#проверка-выпуска).

### Установщик

Для статической проверки скриптов нужен ShellCheck.

```sh
shellcheck install.sh tests/install.sh .github/release.sh desktop/packaging/*.sh
```

[Тест установщика](tests/install.sh) запускается отдельно от Cargo. Ему нужны права root, `chroot` и статически собранный BusyBox (`busybox-static`). Без прав root скрипт завершается с кодом 77. Для запуска с повышенными правами подходит одноразовая виртуальная машина.

```sh
sudo sh tests/install.sh
```

Тест проверяет установку, обновление, откат и удаление во временном `chroot`. Загрузки, управление пользователями и команды systemd и OpenRC имитируются. Работу реальных служб нужно проверять отдельно. Если первым аргументом передать статический бинарник Retriever для Linux, тест также проверит управление экземплярами через CLI, локальное обновление, обновление с имитацией зеркала и удаление с `--purge`.

### ACME

Обычный запуск `cargo test` пропускает [проверку выдачи и продления сертификата](docs/configuration.md#локальная-проверка-acme). Для неё нужны `pebble`, `openssl` и `curl` в `PATH`. Тест использует локальный центр сертификации и не требует публичного домена или прав root.

```sh
cargo test --locked --lib proxy::acme_test::issue_restart_renew -- --ignored --nocapture
```

### Нагрузка

[Локальный генератор](tests/load.md) проверяет передачу через HTTP CONNECT и SSH и чтение из кеша OCI. [Замеры памяти метаданных](docs/load-test.md#память-при-обработке-метаданных) выполняются отдельно с обращением к внешним источникам.
