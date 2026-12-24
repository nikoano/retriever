# Statistics dashboard

[English](dashboard.md) · [Русский](../dashboard.md) · [简体中文](../zh-CN/dashboard.md)

The dashboard is off by default. The `dashboard` section opens a separate read-only port. A single page covers all listeners, routes and upstreams in the process. It has no external assets, supports English, Russian and Simplified Chinese and offers light and dark themes. The [Prometheus](metrics.md) port is independent.

[Retriever Desktop](../../desktop/README.en.md) shows statistics for its embedded instance in the native window. No web port is required. The `history` setting does not affect Desktop history.

## Setup

Add this top-level YAML section and open `http://127.0.0.1:9091/stats` in a browser.

```yaml
dashboard:
  listen: 127.0.0.1:9091
  refreshInterval: 5s
  history: 24h
```

Equivalent settings for an environment file follow.

```sh
RETR_DASHBOARD__LISTEN=127.0.0.1:9091
RETR_DASHBOARD__REFRESH_INTERVAL=5s
RETR_DASHBOARD__HISTORY=24h
```

See the four SSH server examples in [YAML](../../examples/configs/multi-ssh.yaml) and [ENV](../../examples/configs/multi-ssh.env). The mixed [YAML](../../examples/configs/multi-mixed.yaml) and [ENV](../../examples/configs/multi-mixed.env) examples cover SOCKS5, HTTP, HTTPS, a TCP tunnel and monitoring.

## Access

`127.0.0.1` limits access to the local network namespace. Set `0.0.0.0:9091` for a container interface or a Kubernetes Service. Without `auth`, anyone who can reach the port can read the dashboard. With [Hub](management.md) enabled, the dashboard requires `dashboard.auth.password` on any non-loopback address. A username alone is insufficient in this case. Dashboard access covers statistics for all connected agents. Hub receives reports on a separate port using agent tokens. Restrict network access. The report shows route names, listener addresses, connection status and traffic. Keep secrets out of names. The dashboard omits credentials, remote server addresses and the full configuration.

| `dashboard.auth` settings | HTTP Basic |
|---|---|
| Omitted or `{}` | Anonymous |
| Only `password` | The password is required. Any username, including an empty one, works |
| Only `username` | The configured username and a blank password are required. This provides no confidentiality |
| Both `username` and `password` | Both values must match |

Explicitly empty settings are invalid. The environment keys are `RETR_DASHBOARD__AUTH__USERNAME` and `RETR_DASHBOARD__AUTH__PASSWORD`. HTTP Basic alone provides no encryption. This HTTPS example uses an existing certificate and a password from the environment.

```yaml
dashboard:
  listen: 0.0.0.0:9091
  auth:
    username: monitor
    password: ${DASHBOARD_PASSWORD}
  tls:
    mode: manual
    cert: /certs/fullchain.pem
    key: /certs/key.pem
```

## Page and JSON

Only `GET` and `HEAD` are supported. `/` redirects to `/stats` and `/stats.json` returns current counters and history for the selected range. The same access rules apply to all three endpoints. Use [Telegram](telegram.md) for local service management. With temporary settings the page displays a warning and the JSON reports `temporary: true`.

```sh
curl -fsS 'http://127.0.0.1:9091/stats.json?range=1h'
```

- `refreshInterval` sets the browser polling interval from `1s` to `24h`, default `5s`. `history` limits retention from `1s` to `24h`, default `24h`. Set it to `0s` to keep current metrics only.
- `range` accepts `1m`, `5m` (default), `1h` or `24h`. Both minute ranges use 1-second buckets. The hourly and daily views use 15-second and 5-minute buckets respectively. The available history is limited by `history` and the measurements collected so far.
- Rates use bytes per second. 100% CPU corresponds to one logical core. RSS is the resident memory of the process. Local metrics update once a second. Bounded in-memory ring buffers store the history, which a process restart clears.
- `idle` indicates no data yet or an idle [SSH pool](ssh.md) with no sessions. `ok` indicates open SSH sessions or a successful last attempt. `error` indicates a failure and `backoff` means retry is delayed after a connection failure. Each SSH pool lists sessions, channels, latency and traffic.
- Listeners and upstreams measure two sides of the same transfers. Avoid counting them twice. The page also shows DNS, UDP and mirror cache statistics. Certificate expiration dates are read from disk once a minute.

## Selecting an instance on a Hub

Enable `dashboard` and `management.hub` in the same process. Agents only need `management.agent` and can leave their own dashboards off. On `/stats`, expand **Instance** and select **Local Hub** or an agent by name. The list shows status, OS, version and time since the last report. The dashboard displays metrics for the selected instance. When an agent stops reporting, its last report stays visible with a warning.

Omitting `instance` returns local metrics and an `instances` array of agent summaries. To select an agent, use its case-sensitive name from `management.hub.clients`. This example selects `home-pc`.

```sh
curl -fsS 'http://127.0.0.1:9091/stats.json?instance=home-pc&range=1h'
```

| Agent status | Meaning |
|---|---|
| `never` | No reports yet. JSON has `current: null` and no counters |
| `online` | The agent reported activity |
| `idle` | The agent reported that it was idle |
| `stale` | Two reporting intervals passed without a new report |
| `offline` | The agent reported a shutdown or missed three intervals. With SSH pool wake-up disabled, prolonged silence leaves the status at `stale` |

When the agent reaches its detail limit, the dashboard warns that the report is incomplete. Such reports have `partial: true` in JSON. For example, the list of SSH sessions may be shorter than the total number of open sessions.

`lastSeenSecs` counts seconds since Hub received the report. Refreshing the dashboard does not trigger a new report. The chart keeps the last sample of each interval and leaves gaps between sparse samples. History starts over when the agent restarts. With `dashboard.history: 0s`, the dashboard and its JSON omit historical samples even if Hub retains them. Unknown names return HTTP 404. Duplicate `instance` or `range` parameters return HTTP 400. Switching listeners preserves Agent uptime and history. Changing the Hub URL, token or role starts a new report series.
