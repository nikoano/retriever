# Retriever · iOS & iPadOS

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

Клиент для iPhone и iPad с iOS или iPadOS 16 и новее. SwiftUI отвечает за интерфейс, расширение [Packet Tunnel](https://developer.apple.com/documentation/networkextension/nepackettunnelprovider) передаёт IP-пакеты в [общее ядро Rust](../docs/tun.md). Для установки на устройство нужна подписанная сборка. Готового IPA в GitHub Releases нет.

В разделе «Обновления» доступна ручная и ежедневная проверка GitHub Releases. При отключённом VPN и прокси проверка использует выбранный профиль или прямое подключение, если профилей нет. Приложение показывает номер новой версии. Для установки требуется подписанная сборка через действующий канал распространения.

## Подключение

1. В [Desktop](../desktop/README.md) откройте QR-код выхода. В приложении нажмите «Добавить подключение». Подойдут камера на совместимом устройстве, снимок с одним QR-кодом, файл до 4 МиБ или текст. Можно вставить `retriever://`, `vless://`, `socks5://` либо YAML с `upstreams`.
2. Проверьте адреса и выберите один из совместимых выходов. Из YAML переносятся только поля выбранного подключения. Входы, правила и управление остаются на исходном устройстве. Допускается до 128 выходов при импорте и до 128 сохранённых профилей. Для SSH нужны незашифрованный `privateKeyContent` и проверенный `serverHostKey`. На VPS достаточно OpenSSH с разрешённым TCP forwarding.
3. Сохраните профиль. Кнопка «Проверить выход» отправляет через него HTTPS-запрос к `https://registry-1.docker.io/v2/`. При первом подключении согласитесь на добавление VPN. Статус показывает состояние туннеля, счётчики — работу выхода за сеанс.
4. Для автоподключения включите «Подключать по запросу» до запуска. Системное правило действует после подключения, в том числе при закрытом приложении. Нажмите «Отключить» в Retriever, чтобы снять правило. Отключитесь перед сменой или редактированием профиля.

## Трафик и данные

- VPN отправляет IPv4 и IPv6 через один удалённый выход. Включено `includeAllNetworks`, отключено исключение локальных сетей. [Системные исключения iOS](https://developer.apple.com/documentation/networkextension/nevpnprotocol/includeallnetworks) сохраняются. Режим по запросу не гарантирует блокировку трафика при остановке VPN.
- Системные DNS-адреса туннеля используют DoH через выход. Трафик к другим резолверам идёт по обычному маршруту туннеля. Для UDP, включая QUIC, нужен SOCKS5 с UDP ASSOCIATE без [`httpsRelay`](../docs/configuration.md#httpsrelay). После изменения IP первого сервера отключите и снова подключите VPN. «Восстановить связь» сбрасывает состояние соединений без изменения закреплённого адреса.
- Для [turnRelay](../docs/configuration.md#turnrelay) сверьте площадку или адрес TURN и адрес приёмника. В профиле встречи приглашение можно заменить вручную. Площадка определяется по новой ссылке. Пустое поле запрещено. Приложение хранит такие профили, но подключение требует адаптера площадки, которого в сборке нет. Работает статический TURN. Профили с `caFile` не импортируются. Для UDP через SOCKS5 приёмнику нужен `protocol: socks5`.
- В режиме локального прокси приложения на устройстве могут без пароля подключаться к `127.0.0.1:7890` по SOCKS5 и HTTP CONNECT. При переходе в фон прокси останавливается.
- [Hub](../docs/management.md) выключен по умолчанию. Введите HTTPS-адрес и отдельный токен вручную. Agent передаёт сводки через выбранный выход с ролью `monitor`. Для отключения очистите оба поля.
- Ссылки и QR-коды содержат секреты. Профили хранятся в закрытой группе Keychain приложения и доступны при разблокированном устройстве. В общей группе хранится только копия выбранного VPN-подключения, доступная после первой разблокировки. Обе записи привязаны к устройству. В `providerConfiguration` передаётся только UUID профиля. При остановке сохраняется возможность ручного запуска из настроек iOS. Изменение профиля, его удаление, смена выбора или запуск локального прокси удаляют системную конфигурацию Retriever и общую копию.

## Сборка и подпись

На Mac нужны Xcode 26 или новее и Rust из [rust-toolchain.toml](../rust-toolchain.toml). Из корня репозитория можно проверить сборку без подписи. Та же проверка доступна в GitHub Actions при ручном запуске `build.yml` для ветки с флагом `build_ios`. Выбор тега запускает также обычный процесс публикации.

```sh
rustup target add aarch64-apple-ios
cargo test --locked -p retriever-ios --lib
xcodebuild -project ios/Retriever.xcodeproj -scheme Retriever -configuration Release \
  -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build
```

Для симулятора добавьте `rustup target add aarch64-apple-ios-sim x86_64-apple-ios`. [Скрипт Xcode](build-rust.sh) собирает библиотеку под выбранные архитектуры. VPN проверяйте на реальном устройстве.

1. Откройте [Retriever.xcodeproj](Retriever.xcodeproj). В [Retriever.xcconfig](Retriever.xcconfig) выберите свой `RETRIEVER_APP_ID`. Для целей Retriever и RetrieverTunnel укажите одну команду разработчика. Расширение получает суффикс `.tunnel`.
2. Для обоих App ID нужны Network Extensions с `packet-tunnel-provider` и общая группа Keychain `$(AppIdentifierPrefix)$(RETRIEVER_APP_ID).vpn`. Сверьте [права](Shared/Retriever.entitlements) с профилями подписи обоих компонентов. См. [TN3120](https://developer.apple.com/documentation/technotes/tn3120-expected-use-cases-for-network-extension-packet-tunnel-providers) и [TN3134](https://developer.apple.com/documentation/technotes/tn3134-network-extension-provider-deployment).
3. Соберите архив схемы Retriever. Для локальной проверки подписей приложения и расширения, сертификатов, профилей и групп Keychain нужны Xcode и Python 3.

```sh
bash ios/verify-signing.sh /path/to/Retriever.xcarchive/Products/Applications/Retriever.app
```

Скрипт не проверяет отзыв сертификата, разрешение на конкретное устройство или допуск в App Store. Перед распространением проверьте на iPhone и iPad разрешения, импорт QR, выход из сна, Wi-Fi и мобильную сеть, DNS, TCP, UDP, обрыв сервера, остановку и повторный запуск после перезагрузки.
