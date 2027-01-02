# Monitoring multiple instances

[English](management.md) · [Русский](../management.md) · [简体中文](../zh-CN/management.md)

One **Hub** receives reports from several **Agents**. Use [one Telegram bot](telegram.md) on the Hub or its [dashboard](dashboard.md) to view them. Each client keeps its own configuration and continues serving its listeners when the Hub is unreachable. Both roles are off by default.

## Central server

This example starts an HTTPS Hub on port 9200, a local dashboard on 9091 and a bot using a direct connection. Remove either interface if you only need one. Both [management-hub.yaml](../../examples/configs/management-hub.yaml) and its [ENV equivalent](../../examples/configs/management-hub.env) assume an existing certificate for the Hub hostname. Automatic issuance uses the normal [ACME requirements](configuration.md).

```yaml
management:
  hub:
    listen: 0.0.0.0:9200
    tls:
      mode: manual
      cert: ${TLS_CERT}
      key: ${TLS_KEY}
    clients:
      - name: desktop
        token: ${DESKTOP_TOKEN}
      - name: branch
        token: ${BRANCH_TOKEN}
dashboard:
  listen: 127.0.0.1:9091
  auth:
    username: monitor
    password: ${DASHBOARD_PASSWORD}
telegram:
  token: ${TELEGRAM_TOKEN}
  admins: ['${TELEGRAM_ADMIN_ID}']
  transport: direct
  notifications: true
```

1. Configure one entry per Agent, between 1 and 256 entries. Names must be unique ignoring case and contain 1–32 ASCII letters, digits or `-`, `_`, `.`. The names `local`, `.` and `..` are reserved.
2. Generate a separate random token per client, for example with `openssl rand -hex 32`. Tokens accept 16–256 characters from `A–Z a–z 0–9 - . _ ~ + / =`. Give each client only its own token. Keep dashboard passwords and bot tokens separate.
3. Point `TLS_CERT` and `TLS_KEY` to the certificate and key. Hub TLS is required outside loopback. A TLS terminator on the same host may forward `/v1/report` and the `Authorization` header to an HTTP listener at `127.0.0.1:9200`. Agents always use HTTPS.
4. Limit access to the reporting port. Statistics use the separate dashboard port. With a Hub, non-loopback dashboards require a password. Use HTTPS when sending passwords over a network.

## Service catalog for Desktop

A Hub can publish mirror and proxy addresses without running an Agent on workstations. The [YAML example](../../examples/configs/management-catalog.yaml) and [environment example](../../examples/configs/management-catalog.env) listen on `LAN_IP` at ports 3128 (HTTP), 1080 (SOCKS5) and 9200 (Hub over TLS). Both proxies use `UPSTREAM_ADDRESS`. An external mirror already runs at `MIRROR_URL`. Ordinary HTTP and SOCKS5 proxies carry passwords in clear text. Use these listeners on a trusted network only.

1. Add up to 128 entries to `management.hub.services`. Each has `name`, `type` and `url`. Names contain 1–64 ASCII letters, digits or `-`, `_`, `.` and must be unique ignoring case. Use HTTP or HTTPS for `mirror`. A `proxy` also accepts SOCKS5 and SOCKS5H with an explicit port. Supply an address reachable from the client without paths, credentials, query or fragment. Configure actual services separately.
2. Add up to 256 entries to `management.hub.readers`. Give each a name of 1–32 characters, a unique random `token` and an explicit `services` list of exact service names. Reader tokens follow Agent token syntax and must be unique across both lists on a Hub. In the example `CATALOG_TOKEN` grants all three addresses and `GUEST_TOKEN` grants only the mirror. A Hub needs at least one reader or Agent.
3. Check the configuration and start the Hub. On the workstation open [Dev tools → Hub](../../desktop/README.en.md#hub-catalog) and enter the HTTPS origin, for example `https://hub.example.org:9200`, and the reader token. The certificate must match the name or IP. Supply service passwords separately in the tool form. Tools connect directly to selected addresses.
4. To change an address, keep its name, update `url` and apply the Hub configuration. To revoke access, rotate the token, remove the reader or reduce its list. Refresh on the computer to see the changes. Revocation leaves service passwords and previously configured addresses intact.

Desktop sends `GET /v1/services` with `Authorization: Bearer`. If a reverse proxy terminates TLS, forward this path and header without caching. The response has only a `services` array with the names, types and addresses granted to the token. Empty grants return an empty array. An invalid token returns 401. With no readers the endpoint returns 404. Reader tokens cannot submit Agent reports or retrieve jobs.

## Client

On [Android](../../android/README.en.md) and [iOS](../../ios/README.en.md), enter the Hub HTTPS origin and a separate device token in profile settings. Clear both fields to disable reporting. Both VPN and local proxy modes send reports through the selected upstream with the `monitor` role. Importing YAML, links or QR codes does not transfer Hub access. Desktop does not run Agent in VPN mode.

Set `HUB_URL=https://hub.example.org:9200` using your Hub address, and set `DESKTOP_TOKEN` from the `desktop` entry. Omit paths, query parameters and credentials from the URL. To use a private CA, set `management.agent.caFile` to a PEM file replacing the built-in trust roots. Hostname checks remain enabled.

```yaml
socks:
  listen: 127.0.0.1:1080
upstreams:
  - name: local
    type: direct
management:
  agent:
    url: ${HUB_URL}
    token: ${DESKTOP_TOKEN}
    via: [local]
    interval: 1m
    idleInterval: 10m
    allowControl: false
```

The [YAML](../../examples/configs/management-agent.yaml) and [ENV](../../examples/configs/management-agent.env) examples start local SOCKS5 and report directly. To reuse an existing profile, add `management.agent` and list the profile's upstream names in `via`. With no `via`, all configured upstreams are tried in order. At least one upstream is required. Reporting opens no client listener.

Adding an upstream through the Desktop wizard or `retr setup` preserves the Agent route. If `management.agent.via` is missing, the wizard fills it with the original upstream names in their original order. An explicit list stays unchanged.

From the project root, check the configurations with the variables for each example. On the server and client start the corresponding configuration separately by replacing `check` with `run`. Checking a configuration does not register the client. Look for its first report on the dashboard or under **Экземпляры** (Instances) in the Telegram bot.

```sh
retriever check -c examples/configs/management-hub.yaml
retriever check -c examples/configs/management-agent.yaml
```

## Adding a device and revoking access

Devices currently require manual registration. The **QR-код** (QR code) button in the [Telegram bot](telegram.md) transfers a single connection. Hub registration requires a separate token.

1. Add a new name and a unique token to `management.hub.clients` as shown above. Check the configuration and restart the Hub with the new settings. Over a secure channel, give the device the Hub HTTPS origin and only its own token.
2. Set `management.agent.url` and `management.agent.token` on the device, start the Agent and wait for its first report under **Экземпляры**. The default role is `monitor`. Grant additional permissions on the client itself.
3. To revoke access, remove the entry from the persistent Hub configuration or replace its token. For the last entry, replace the token or disable the Hub. Restart the Hub with the changes. For a planned rotation, also set the new token on the Agent, restart it and check its first report.

The running Hub returns `401` on the next request with the old token. Revocation does not cancel a job already delivered or stop local services. Give each device its own [SSH](ssh.md) key so you can revoke it independently. If a device is lost, revoke its key on the SSH server and close its active sessions separately.

### Proposed Add Device flow on the Hub

This flow is not implemented yet. The proposed QR code would contain only the Hub HTTPS origin and a short-lived, single-use invitation. The device would verify the Hub certificate and bind its request to a device key. After comparing a code on both screens, the administrator would approve the device and the Hub would issue a separate token. The initial role would be `monitor`. SSH keys would stay out of the invitation.

After a disconnect, only the same device could retry the request without creating a second registration. Cancellation or expiry would invalidate an unused invitation. After registration, the administrator could revoke the device token on the Hub even when the device is offline. Revocation must survive Hub restarts.

## Reporting over SSH

If the client already has an [SSH upstream](ssh.md), it can report through the same session. See the [YAML](../../examples/configs/management-agent-ssh.yaml) and [ENV](../../examples/configs/management-agent-ssh.env) examples for `branch` with the `relay` upstream.

```yaml
management:
  agent:
    url: ${HUB_URL}
    token: ${BRANCH_TOKEN}
    via: [relay]
    interval: 1m
    idleInterval: 10m
    wakeSsh: false
    allowControl: false
```

When the Hub and SSH server run on the same host, `https://127.0.0.1:9200` through this SSH upstream refers to the remote loopback address. The certificate needs the corresponding IP SAN. Alternatively, use a certified DNS name that the SSH server resolves to the Hub in `dns.mode: auto`.

By default `wakeSsh: true` allows a report to open an SSH session. With `false`, the Agent uses a free channel on an already established session. A sleeping or fully occupied pool skips the report without falling back to direct access. This mode does not extend `idleTimeout`. The client may remain in `never` until the first active session.

## Viewing reports

In Android VPN mode the upstream counters can include service connections. TCP totals count streams carried by the VPN. Direct connections allowed by split tunneling are excluded.

Tap **Экземпляры** (Instances) in Telegram, or open `/stats` in a browser and select an instance. Use the exact configured name in JSON requests. The following command prompts for the dashboard password.

```sh
curl -fu monitor 'http://127.0.0.1:9091/stats.json?instance=desktop&range=1h'
```

| State | Meaning |
|---|---|
| `never` | No report yet |
| `online` | The last report indicated activity |
| `idle` | The agent reported being idle |
| `stale` | Two expected intervals have elapsed without a report |
| `offline` | The agent reported shutdown or missed three intervals. Without SSH wake-up, silence alone keeps the state at `stale` |

Agents report at startup. The active interval is `interval` (default `1m`), the idle interval is `idleInterval` (default `10m`). Use whole seconds between 1 second and 24 hours. The idle interval must be at least as long as the active interval. New traffic and errors can trigger earlier updates. Failed sends retry with increasing delays up to a minute or the active interval, whichever is shorter. During a graceful shutdown, the Agent attempts a final report within the remaining shutdown budget.

## Access and storage

- The Hub identifies a client entry by its Bearer token. The Agent uses this token for HTTPS POST `/v1/report` and for polling `/v1/control` when remote control is enabled. The dashboard uses separate credentials.
- Reports contain version, OS, architecture, uptime, temporary status, CPU, RSS, listener, upstream, SSH, DNS, UDP and cache counters, and certificate expiry. Names and listening addresses are visible. Keep secrets out of names. Reports exclude connection contents, YAML, credentials, keys and logs.
- The report limit is 128 KiB. Large lists are shortened and flagged with `partial: true`. Totals are retained. Data usage depends on the number of listeners and sessions, the report frequency and HTTPS overhead.
- The Hub keeps the latest report and up to 24 hours of chart samples in memory. Timestamps use Hub receipt time. The dashboard limits visible history using its `history` setting. Missing samples are not backfilled. A new Agent run resets its chart. Restarting the Hub discards all reports. Switching listeners preserves Agent uptime and history. Changing the Hub URL, token or role starts a new report series.
- Both roles can coexist. An upstream Hub receives only this process's own statistics. Other clients are not forwarded.

## Remote control through Telegram

By default an Agent only reports statistics. Set `management.agent.role` on the client to grant more access. The role applies to all administrators of the Hub bot. The web dashboard stays read-only. Clients need no separate bot or inbound management port.

The [Linux terminal interface](install.md#terminal-interface) on the Hub offers the same commands to the process owner and root, subject to Agent permissions. Catalog reader tokens and dashboard passwords grant no command access.

| Role | Allowed actions |
|---|---|
| `monitor` | View reports. The Agent does not poll for jobs |
| [`diagnostics`](../../examples/configs/management-diagnostics.yaml) | Also run Doctor and check routing for a public domain |
| [`control`](../../examples/configs/management-control.yaml) | Also reconnect SSH and switch configured listeners on and off |
| [`admin`](../../examples/configs/management-admin.yaml) | Also try a local profile, keep it, undo the trial or restore startup settings |

You may omit `allowControl`. If retained from a previous version, `false` works only with `monitor`. Setting it to `true` requires one of the three higher roles. Upgrade the Hub first. Older Agents can keep reporting.

### Trial profile example

The client initially runs SOCKS5. The `with-http` profile adds HTTP on port 3128. Use the same `DESKTOP_TOKEN` as in the Hub example. The [ENV equivalent](../../examples/configs/management-admin.env) uses a single `RETR_MANAGEMENT__AGENT__PROFILES` variable.

```yaml
socks:
  name: apps
  listen: 127.0.0.1:1080
upstreams:
  - name: local
    type: direct
management:
  agent:
    url: ${HUB_URL}
    token: ${DESKTOP_TOKEN}
    via: [local]
    role: admin
    pollInterval: 15s
    rollbackTimeout: 5m
    profiles:
      with-http:
        upstreams:
          - name: local
            type: direct
        socks:
          name: apps
          listen: 127.0.0.1:1080
        http:
          name: build
          listen: 127.0.0.1:3128
```

1. After the first report and poll, open **Экземпляры → desktop → Управление клиентом** on the Hub. Choose **Пробные профили**, select `with-http` and check the client name before confirming.
2. Select **Обновить** to check the result. The Agent validates the settings and checks access to the same Hub using the trial profile's selected upstream. A failed check leaves the current profile active. Reaching the Hub does not guarantee access to all external services.
3. Test port 3128. Before the deadline, choose **Оставить пробный профиль** and confirm, or use **Откатить пробный профиль**. Allow time for the next poll. The timer stops when the Agent executes the confirmation.
4. Without confirmation the Agent restores its previous settings even if the Hub is unavailable. If a port is busy and recovery fails, the Agent shuts down unconfirmed services and retries every 5 seconds. Confirmed changes and listener switches stay in memory until restart or restoration. Configuration files and saved Desktop profiles remain untouched.

Configure up to 64 profiles. Names contain 1–32 ASCII letters, digits, `-`, `_` or `.`. Each profile contains a complete set of services and upstreams. The `management` and `telegram` sections are inherited and cannot be supplied in a profile. Each profile must define the upstream names used by `agent.via`. Remote users cannot choose file paths, send arbitrary YAML, read keys or execute OS commands.

### Permissions and delivery

- Doctor probes a fixed HTTPS endpoint. Domain checks use DNS and SmartDNS rules without opening TCP connections to the requested domain. IP addresses, URLs and local names are rejected.
- Only client-defined listeners can be switched. The Hub, dashboard, metrics and reverse SSH ports are excluded. With a direct upstream, even the last user listener can be disabled. The Agent keeps polling. With `wakeSsh: false`, the last listener capable of waking a sleeping SSH pool is protected. An explicit trial check may open an SSH session.
- Roles above `monitor` use `POST /v1/control` at the same HTTPS origin with the client's token. Reverse proxies must also pass `HEAD /v1/control` with `Authorization` for preflight checks. Polling is independent of reports. `pollInterval` defaults to 15 seconds and accepts 2–60 seconds. `rollbackTimeout` defaults to 5 minutes, must be between 30 seconds and 1 hour and cover at least three polls.
- Each client can have one outstanding job. Delivery expires after 120 seconds. Once dispatched, a result is expected within 180 seconds. The Hub checks the client session, configuration revision and permissions, then issues a job once. If a reply is lost, the outcome may be unknown. Refresh the card first. Restarting or reconfiguring the Hub clears its queue. A sleeping SSH pool may miss a job.
- State changes require confirmation. Buttons are bound to a chat, instance and revision. Local temporary configurations block remote changes. The Hub receives only names of selectable profiles, listeners and SSH upstreams plus brief results. Local bot YAML exports still include local secrets. Restrict administrator access.
