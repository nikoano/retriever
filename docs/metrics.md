# Метрики Prometheus

[English](en/metrics.md) · [Русский](metrics.md) · [简体中文](zh-CN/metrics.md)

По умолчанию экспорт метрик отключён. Секция `metrics` включает отдельный HTTP-порт. На пути `/metrics` доступны GET и HEAD. Успешный ответ содержит `Cache-Control: private, no-store`. В [примере YAML](../examples/configs/metrics.yaml) зеркало и метрики доступны только на локальной машине. Есть также [вариант с переменными окружения](../examples/configs/metrics.env).

Retriever использует `TextEncoder` из библиотеки Prometheus. Формат ответа остался прежним — `text/plain; version=0.0.4; charset=utf-8`. Семейства метрик без измерений пропускаются. Например, без выходов SSH нет и метрик их пулов. Нулевые значения настроенных пулов выводятся.

Счётчики в памяти также используют [Telegram-бот](telegram.md) и [панель статистики](dashboard.md). Каждый из них можно включить независимо от экспорта Prometheus. Общие счётчики обнуляются при перезапуске процесса. При смене конфигурации сохраняются данные неизменённых входов и выходов.

```yaml
mirror:
  listen: 127.0.0.1:8080
  publicUrl: http://127.0.0.1:8080
  auth:
    password: ${MIRROR_PASSWORD}
metrics:
  listen: 127.0.0.1:9090
  auth:
    username: prometheus
    password: ${METRICS_PASSWORD}
upstreams:
  - type: direct
```

Команды выполняются из корня репозитория. В окружении должны быть заданы два разных пароля, `MIRROR_PASSWORD` для зеркала и `METRICS_PASSWORD` для Prometheus.

```sh
retriever check -c examples/configs/metrics.yaml
retriever run -c examples/configs/metrics.yaml
```

Для проверки в другом терминале можно использовать curl. Для логина `prometheus` он запросит пароль метрик.

```sh
curl -fu prometheus http://127.0.0.1:9090/metrics
```

Адрес задаётся как IP и порт. Другие способы задания — `RETR_METRICS__LISTEN=127.0.0.1:9090`, `--set metrics.listen=127.0.0.1:9090` или `--metrics-listen 127.0.0.1:9090`. Для IPv6 используются скобки, например `--metrics-listen '[::1]:9090'`.

На loopback авторизация необязательна, вне loopback обязательна HTTP Basic. Используются `metrics.auth.username` и `metrics.auth.password`. Флаг `--no-auth` относится только к зеркалу. Для удалённого сбора метрик стоит ограничить доступ сетью мониторинга и [настроить TLS](configuration.md#зеркало-и-tls) в `metrics.tls` по тем же правилам, что у HTTP-прокси. HTTP Basic сам по себе не шифрует пароль.

## Настройка сбора

Пример [настроек Prometheus](https://prometheus.io/docs/prometheus/latest/configuration/configuration/) для той же машины и того же сетевого пространства имён. Файл `/etc/prometheus/retriever.password` должен содержать значение `METRICS_PASSWORD` и быть доступен для чтения службе Prometheus.

```yaml
scrape_configs:
  - job_name: retriever
    scrape_interval: 15s
    metrics_path: /metrics
    basic_auth:
      username: prometheus
      password_file: /etc/prometheus/retriever.password
    static_configs:
      - targets: ["127.0.0.1:9090"]
```

Если порт 9090 уже занят самим Prometheus, можно запустить Retriever с `--metrics-listen 127.0.0.1:9092` и заменить порт в `targets` и команде проверки.

## Входы и выходы

В метриках по портам метка `listener` содержит имя входа, `type` — тип входа. У выхода `upstream` содержит имя из `upstreams`, `transport` — транспорт. У безымянного выхода вместо имени используется его порядковый номер с единицы. Если менять порядок таких выходов, у меток изменится смысл. Для долгосрочного мониторинга лучше задавать имена явно.

Один вход может последовательно попробовать несколько выходов из `via`. Два входа могут использовать один SSH-пул. Чтобы получить общий трафик клиентов без повторного подсчёта, нужно суммировать только входы.

Примеры запросов PromQL для числа открытых соединений по входам, скорости отправки данных выходом и числа SSH-каналов в пуле.

```promql
sum by (listener) (retriever_listener_connections_active)
sum by (upstream) (rate(retriever_upstream_sent_bytes_total[5m]))
retriever_ssh_channels
```

## Показатели

Счётчики с суффиксом `_total` накапливаются с момента запуска служб. Остальные показатели отражают текущее состояние. Метка `service` различает `socks`, `http`, `mirror`, `tunnel`, `ssh`, `sni`, `vless` и `telegramWeb`. Запросы к порту мониторинга не увеличивают счётчики клиентских подключений. Показатели `cache_*` доступны при включённом дисковом кеше.

Для HTTPS-прокси без домена подключение учитывается с начала TCP-соединения. Для именованных входов Telegram WEB, HTTPS-прокси и зеркала учёт начинается после выбора имени по SNI, в том числе на [общем порту TLS](configuration.md#общий-порт-tls). Ошибки последующего рукопожатия входят в общее число подключений. Счётчики байтов учитывают полезные данные после TLS.

С версии 0.8.0 значение `transport="vless"` в [метриках выходов VLESS](vless.md) заменено на `vless-tls`, `vless-tls-vision`, `vless-reality` или `vless-reality-vision`. Те же названия показываются в Telegram. Для всех четырёх режимов подойдёт фильтр `transport=~"vless-.*"`. Входящим подключениям по-прежнему соответствует `service="vless"`.

У [SmartDNS](smart-dns.md) счётчики DNS объединяют запросы по UDP, TCP, DoT и DoH. Подключение с меткой `service="sni"` учитывается после установления соединения с сайтом. Один DNS-ответ может привести к нескольким подключениям или ни к одному.

| Имя | Значение |
|---|---|
| `retriever_listener_connections_total` | Принятые подключения или запросы DNS по входам. |
| `retriever_listener_connections_active` | Открытые клиентские подключения по входам. |
| `retriever_listener_connection_errors_total` | Ошибки подключений или DNS-ответы `SERVFAIL` по входам. |
| `retriever_listener_received_bytes_total` | Байты от клиентов, включая полезные данные SOCKS5 UDP и сообщения DNS. |
| `retriever_listener_sent_bytes_total` | Байты клиентам по входам. |
| `retriever_upstream_connections_total` | Попытки подключения к целям, включая установку ассоциаций SOCKS5 UDP. |
| `retriever_upstream_connections_active` | Активные исходящие потоки и ассоциации SOCKS5 UDP. |
| `retriever_upstream_connection_errors_total` | Неудачные попытки подключения к целям или создания ассоциаций SOCKS5 UDP. |
| `retriever_upstream_received_bytes_total` | Байты от целей через выбранный выход. |
| `retriever_upstream_sent_bytes_total` | Байты целям через выбранный выход. |
| `retriever_connections_total` | Число подключений клиентов. |
| `retriever_connections_active` | Текущие подключения клиентов. |
| `retriever_connection_errors_total` | Ошибки при обработке подключений. Коды ответов HTTP учитываются отдельно. |
| `retriever_received_bytes_total` | Байты, прочитанные от клиентов. |
| `retriever_sent_bytes_total` | Байты, отправленные клиентам. |
| `retriever_http_responses_total` | Ответы HTTP-прокси, Telegram WEB и зеркала по классам `code` от `1xx` до `5xx`. Несовпадение имени HTTP с SNI (421) учитывается в `4xx` выбранного по SNI входа. |
| `retriever_dns_queries_total` | Обработанные запросы SmartDNS. |
| `retriever_dns_proxied_total` | Локальные DNS-ответы по правилам проксирования, включая пустые ответы для отсутствующего семейства адресов и запросов HTTPS/SVCB. |
| `retriever_dns_failures_total` | Ответы SmartDNS с кодом `SERVFAIL`. |
| `retriever_udp_associations` | Текущее число установленных ассоциаций SOCKS5 UDP. |
| `retriever_upstream_udp_associations_total` | Попытки создать ассоциацию UDP по выходам `direct` и `socks5` со значением `result`, равным `success` или `error`. |
| `retriever_udp_datagrams_total` | Переданные датаграммы, `direction` равен `to_target` или `to_client`. |
| `retriever_udp_bytes_total` | Байты UDP по тому же направлению без заголовков SOCKS5. |
| `retriever_upstream_dials_total` | Попытки подключения к целям по выходу и типу транспорта. Значения `result` — `success` или `error`. |
| `retriever_upstream_last_dial_success` | Последняя попытка подключения к цели через выход. Успех — 1, ошибка — 0, до первой попытки — `NaN`. Обращения к Telegram, обновления списков и GeoIP исключены. |
| `retriever_upstream_backoff` | Пауза 5 секунд после сбоя TCP-подключения к самому прокси (SOCKS5, HTTP, HTTPS или VLESS). Во время паузы значение равно 1. Если выход последний или единственный в конкретном `via`, этот маршрут всё равно пробует его. Для UDP учитываются только совместимые выходы. Ошибка TCP-подключения для UDP ASSOCIATE включает ту же паузу. |
| `retriever_ssh_connections` | Установленные SSH-соединения пула. |
| `retriever_ssh_handshakes` | SSH-соединения в процессе установления. |
| `retriever_ssh_channels` | Активные SSH-каналы. |
| `retriever_ssh_queued` | Запросы в очереди пула. |
| `retriever_ssh_disconnects_total` | Непредвиденные разрывы SSH-соединений. |
| `retriever_ssh_failures_total` | Неудачные попытки установления SSH-соединений. |
| `retriever_ssh_rtt_seconds` | Сглаженное время прохождения сигнала туда и обратно. Без измерений — 0. |
| `retriever_ssh_channel_open_seconds` | Сглаженное время открытия канала. Без измерений — 0. |
| `retriever_cache_lookups_total` | Обращения к кешу после ожидания параллельной загрузки, `result` равен `hit` или `miss`. |
| `retriever_cache_files` | Полностью записанные объекты. |
| `retriever_cache_bytes` | Байты кеша с учётом места, зарезервированного под запись. |
| `retriever_cache_pending` | Незавершённые записи. |

Сбор метрик не создаёт пробных подключений и не мешает закрытию простаивающих SSH-сессий. Отказ конкретной цели может дать 0 в `retriever_upstream_last_dial_success` даже при исправном выходе. Подробные данные по отдельным сессиям показываются в `/stats` и `/stats.json`. Их временные идентификаторы не становятся метками Prometheus.
