# Prometheus metrics

[English](metrics.md) · [Русский](../metrics.md) · [简体中文](../zh-CN/metrics.md)

Metrics export is off by default. The `metrics` section enables a separate HTTP listener. It accepts GET and HEAD on `/metrics`. Successful responses include `Cache-Control: private, no-store`. Both the mirror and metrics are local to the host in the [YAML example](../../examples/configs/metrics.yaml). An [environment file](../../examples/configs/metrics.env) is also available.

Retriever uses the Prometheus `TextEncoder`. The response format remains `text/plain; version=0.0.4; charset=utf-8`. Metric families without samples are omitted. For example, SSH pool metrics are absent if no SSH upstreams are configured. Configured pools still report zero values.

The [Telegram bot](telegram.md) and [dashboard](dashboard.md) use the same in-memory counters. They also work with Prometheus export disabled. Restarting the process resets the aggregate counters. Unchanged listeners and upstreams keep their counters across configuration changes.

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

Run these commands from the repository root with two separate passwords in the environment, `MIRROR_PASSWORD` for the mirror and `METRICS_PASSWORD` for Prometheus.

```sh
retriever check -c examples/configs/metrics.yaml
retriever run -c examples/configs/metrics.yaml
```

From another terminal, curl can check the endpoint. It prompts for the metrics password for the `prometheus` account.

```sh
curl -fu prometheus http://127.0.0.1:9090/metrics
```

Use an IP address and port for the listener. Other ways to set the address include `RETR_METRICS__LISTEN=127.0.0.1:9090`, `--set metrics.listen=127.0.0.1:9090` and `--metrics-listen 127.0.0.1:9090`. Use brackets around IPv6 addresses, for example `--metrics-listen '[::1]:9090'`.

HTTP Basic authentication is optional on loopback and required on other addresses. Configure `metrics.auth.username` and `metrics.auth.password`. The `--no-auth` flag affects the mirror only. For remote scrapes, restrict access to the monitoring network and [configure TLS](configuration.md#mirror-and-tls) in `metrics.tls` as for the HTTP proxy. Basic authentication alone does not encrypt the password.

## Scrape configuration

This [Prometheus configuration](https://prometheus.io/docs/prometheus/latest/configuration/configuration/) assumes that both processes run on the same host in the same network namespace. The file `/etc/prometheus/retriever.password` must hold the value of `METRICS_PASSWORD` and be readable by the Prometheus service.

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

If Prometheus already listens on port 9090, start Retriever with `--metrics-listen 127.0.0.1:9092` and update the port in `targets` and the curl command.

## Listeners and upstreams

The `listener` label identifies a listener by name and `type` gives its protocol. On an upstream, `upstream` is the name from `upstreams` and `transport` is its transport. An unnamed upstream uses its one-based position as its label. Reordering unnamed upstreams changes what their labels mean. Use explicit names for long-term monitoring.

A listener can try several upstreams in its `via` list. Several listeners can also share an SSH pool. To avoid counting client traffic twice, sum only the listener counters.

These PromQL queries show open connections by listener, outbound data rate by upstream and the number of SSH channels per pool.

```promql
sum by (listener) (retriever_listener_connections_active)
sum by (upstream) (rate(retriever_upstream_sent_bytes_total[5m]))
retriever_ssh_channels
```

## Metric reference

Counters ending in `_total` accumulate since the services started. Other metrics report current values. The `service` label distinguishes `socks`, `http`, `mirror`, `tunnel`, `ssh`, `sni`, `vless` and `telegramWeb`. Scrapes do not increment the client connection counters. Metrics with `cache_*` are available when the disk cache is enabled.

An HTTPS proxy without a domain counts connections from TCP accept. Named Telegram WEB, HTTPS proxy and mirror listeners start counting after SNI selection, including on a [shared TLS port](configuration.md#shared-tls-port). The totals include subsequent handshake failures. Byte counters measure payload after TLS.

As of 0.8.0, [VLESS upstream metrics](vless.md) use `vless-tls`, `vless-tls-vision`, `vless-reality` or `vless-reality-vision` in place of `transport="vless"`. Telegram shows the same names. Use `transport=~"vless-.*"` to match all four modes. The inbound label remains `service="vless"`.

The DNS counters for [SmartDNS](smart-dns.md) combine queries over UDP, TCP, DoT and DoH. Retriever counts a connection with `service="sni"` once the connection to the website is established. A DNS response may lead to several connections or none.

| Name | Meaning |
|---|---|
| `retriever_listener_connections_total` | Accepted connections or DNS queries per listener. |
| `retriever_listener_connections_active` | Open client connections per listener. |
| `retriever_listener_connection_errors_total` | Connection errors or DNS `SERVFAIL` responses per listener. |
| `retriever_listener_received_bytes_total` | Bytes from clients, including SOCKS5 UDP payloads and DNS messages. |
| `retriever_listener_sent_bytes_total` | Bytes to clients per listener. |
| `retriever_upstream_connections_total` | Destination connection attempts, including SOCKS5 UDP association setup. |
| `retriever_upstream_connections_active` | Active outbound streams and SOCKS5 UDP associations. |
| `retriever_upstream_connection_errors_total` | Failed destination connection attempts or SOCKS5 UDP association setup failures. |
| `retriever_upstream_received_bytes_total` | Bytes from destinations through the selected upstream. |
| `retriever_upstream_sent_bytes_total` | Bytes to destinations through the selected upstream. |
| `retriever_connections_total` | Client connection count. |
| `retriever_connections_active` | Open client connections. |
| `retriever_connection_errors_total` | Connection handling errors. HTTP statuses are counted separately. |
| `retriever_received_bytes_total` | Bytes read from clients. |
| `retriever_sent_bytes_total` | Bytes sent to clients. |
| `retriever_http_responses_total` | HTTP proxy, Telegram WEB and mirror responses by status class, with `code` from `1xx` to `5xx`. HTTP 421 for a hostname mismatch counts toward `4xx` on the listener selected by SNI. |
| `retriever_dns_queries_total` | SmartDNS queries processed. |
| `retriever_dns_proxied_total` | Local DNS responses selected by proxy rules, including empty responses for an unconfigured address family and for HTTPS/SVCB queries. |
| `retriever_dns_failures_total` | SmartDNS responses with the `SERVFAIL` code. |
| `retriever_udp_associations` | Established SOCKS5 UDP associations. |
| `retriever_upstream_udp_associations_total` | UDP association attempts through `direct` and `socks5` exits, with `result` of `success` or `error`. |
| `retriever_udp_datagrams_total` | Forwarded datagrams by `direction`, either `to_target` or `to_client`. |
| `retriever_udp_bytes_total` | UDP payload bytes by the same direction, excluding SOCKS5 headers. |
| `retriever_upstream_dials_total` | Destination connection attempts by upstream and transport. The `result` is `success` or `error`. |
| `retriever_upstream_last_dial_success` | Most recent destination connection attempt through this upstream. Success is 1, failure is 0, and the value is `NaN` before the first attempt. Telegram API calls, list refreshes and GeoIP downloads are excluded. |
| `retriever_upstream_backoff` | A value of 1 indicates a five-second pause after a TCP connection to the proxy itself (SOCKS5, HTTP, HTTPS or VLESS) failed. A route still tries its final or only upstream in `via` during the pause. UDP counts only compatible exits. A failed TCP connection for UDP ASSOCIATE triggers the same pause. |
| `retriever_ssh_connections` | Established SSH pool connections. |
| `retriever_ssh_handshakes` | SSH connections being established. |
| `retriever_ssh_channels` | Active SSH channels. |
| `retriever_ssh_queued` | Requests in the pool queue. |
| `retriever_ssh_disconnects_total` | Unexpected SSH disconnects. |
| `retriever_ssh_failures_total` | Failed SSH handshakes. |
| `retriever_ssh_rtt_seconds` | Smoothed round-trip time. Zero without samples. |
| `retriever_ssh_channel_open_seconds` | Smoothed channel opening time. Zero without samples. |
| `retriever_cache_lookups_total` | Cache lookups after concurrent download coordination, with `result` of `hit` or `miss`. |
| `retriever_cache_files` | Committed cache entries. |
| `retriever_cache_bytes` | Cache size in bytes including space reserved for writes. |
| `retriever_cache_pending` | Writes in progress. |

Scraping does not trigger connection probes or keep idle SSH sessions open. An unavailable destination can cause `retriever_upstream_last_dial_success` to report 0 even if the upstream is healthy. Individual SSH sessions appear in `/stats` and `/stats.json`. Their short-lived identifiers are excluded from Prometheus labels.
