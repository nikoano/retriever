# Managing Retriever from Telegram

[English](telegram.md) · [Русский](../telegram.md) · [简体中文](../zh-CN/telegram.md)

The optional bot runs inside Retriever. Omit the `telegram` section to keep it disabled. It uses [getUpdates long polling](https://core.telegram.org/bots/api#getupdates) and needs no inbound port. Give each running instance its own bot without an active webhook.

See the complete [YAML](../../examples/configs/telegram.yaml) and [.env](../../examples/configs/telegram.env) examples. They use a token issued by [BotFather](https://t.me/BotFather), a numeric administrator ID, an instance name and the server IP. Add the following top-level section to an existing configuration.

```yaml
telegram:
  token: ${TELEGRAM_TOKEN}
  admins: ['${TELEGRAM_ADMIN_ID}']
  instanceName: ${INSTANCE_NAME}
  serverIp: ${SERVER_IP}
  transport: upstreams
  notifications: true
  doctorUrl: https://registry-1.docker.io/v2/
  rollbackTimeout: 5m
```

- `admins` accepts positive numeric user IDs as integers or strings. All administrators have the same permissions. The bot responds only in private chats with the listed users.
- `instanceName` and `serverIp` label each message. Both are optional. The defaults are Retriever and the value of `smartDns.publicIp` if available. The bot never contacts an external IP detection service.
- The default `transport: upstreams` sends requests to `api.telegram.org` through the configured [outbound connections](configuration.md) in order. This mode requires at least one exit. With `transport: direct` the bot connects directly regardless of other services’ settings.
- `notifications` defaults to false. Other services keep running when Telegram is unavailable. The bot retries with a delay of up to 60 seconds.
- `doctorUrl` sets the HTTPS address used to test the draft’s upstreams. The default is `https://registry-1.docker.io/v2/`. Choose an address reachable through the upstreams under test. The URL must have no username, password, query or fragment.
- `rollbackTimeout` sets the trial duration. It defaults to `5m` and must be at least `1s`. Each time you apply a draft, choose whether to enable the timer.

> **Every administrator can retrieve all configuration secrets and restart services.** Exports of the startup configuration, the temporary configuration and drafts include passwords, tokens and inline keys in full. Telegram receives the values and files you send. They can remain in the chat history after Retriever restarts. Each export, application or manual rollback requires a separate one-time confirmation within 90 seconds.

## Menu and diagnostics

`check` validates configuration syntax without contacting Telegram. Once `run` starts, each administrator should open a private chat with the bot and send `/start`. Bot menus and reports are in Russian.

| Commands | Result |
|---|---|
| `/start` `/help` `/menu` `/status` | Main menu, version, uptime and traffic |
| `/stats` | Counters since startup and process memory |
| `/diagnose` `/why` | Domain and route check |
| `/smartdns` | [SmartDNS rules](smart-dns.md) and refresh status |
| `/sources` | Checks, changes and errors for each [source](routing.md) and GeoIP |
| `/dns` | Query statistics and resolver status |
| `/upstreams` | Last connection attempts and [SSH pool](ssh.md) status |
| `/mirror` | Mirror address, cache usage and hits |
| `/tls` | Expiry dates from certificate files and the ACME cache |
| `/config` | Settings, configuration editor, YAML export and temporary changes |

The SmartDNS menu and `/sources` show six entries per page. Each file or URL is identified by its route and its position in the configuration. A dash means that the date is unknown. A recent successful check does not imply a recent content change.

Send `example.org` or `/why example.org` to run a check. Only the hostname is used from a URL. Retriever checks DNS, a TLS connection to a public IP on TCP 443 and a `HEAD /` response. A reachable website may return 401 or 405. For SmartDNS the bot reports the overall route and the matching rule for each listed IP. A single address that requires proxying selects `proxy` for the domain. If the TLS check fails, the bot tries a separate address lookup. Results reflect connectivity from the server. A client device may see a different result.

The report identifies the IP that completed the TLS handshake. For a `proxy` route, only IPs eligible for SNI forwarding are tried. A `direct` address on a fallback exit cannot confirm a `proxy` route. Telegram, list refreshes and GeoIP downloads do not change client dial counters or the last client dial result.

Manual refreshes run in the background. The bot keeps responding to commands, prevents concurrent manual runs and sends the result to the requesting administrator. List and GeoIP downloads have separate network timeouts of 30 and 90 seconds respectively.

Use the buttons to refresh lists and GeoIP data, clear the DNS cache, delete completed mirror cache entries or reconnect SSH. The last two actions require one-time confirmation within 90 seconds. Reconnecting may interrupt active connections.

When notifications are enabled, the bot checks the latest outbound connection results, reverse SSH port readiness, list and GeoIP updates, certificate availability and the seven-day expiry threshold once a minute. It reports state changes and recovery of Telegram connectivity. Delivery depends on Telegram being reachable. Statistics and confirmations live in memory. A restart skips queued commands and invalidates old buttons. If Telegram is temporarily unavailable, the bot keeps the latest change to each warning in memory.

Keep the token in an environment secret. Avoid sending links with passwords or secret parameters even for diagnostics. Telegram receives the entire original message.

## Testing a configuration on the server

In a private chat, choose “Настройки” (Settings) or send `/config`. Each administrator has a separate draft in memory. Edits affect only that draft. Applying a draft changes the entire Retriever instance.

1. Choose “Создать” for an empty draft, “Из стартовой” to copy the startup configuration or “Из временной” to copy the active temporary configuration. Use “Мой черновик” to resume editing. The startup configuration already combines YAML, environment variables and command-line overrides. File references remain paths. The export does not include the referenced files.
2. Choose “Шаблоны” (Templates) for SOCKS5, HTTPS with a website, VLESS over TLS or REALITY, SSH and tunnels, SmartDNS, the mirror or Telegram. The wizard asks for each value in turn. A template replaces the entire draft. Use the buttons to edit nested fields, add or delete list items and replace individual sections with YAML fragments.
3. To load a complete document, choose “Импорт YAML” (Import YAML) and send text or a file up to 1 MiB. Use a single YAML document with a top-level mapping, unique keys and at most 24 levels of nesting. The bot treats `${NAME}` in chat input as literal text. Retriever expands server environment variables only during normal startup.
4. For manual deployment, select “Скачать YAML” (Download YAML). To test on this server, select “Применить” (Apply). The bot always runs Doctor before asking for confirmation.

### Checking a draft

- **“Проверить” (Check)** validates settings and files for temporary and standalone use. It skips port and remote connectivity checks.
- **“Doctor”** runs the network check on demand. The bot reports the result for each upstream. Active services continue running.
- **“Применить” (Apply)** runs Doctor again on every attempt, even after a successful manual check. The switch waits for both the check and your confirmation.

Like `retr doctor`, the bot establishes TLS and sends `HEAD` to the configured URL through each upstream independently, with no failover. It tests up to eight upstreams at once, allowing up to 30 seconds for each. A `4xx` response, including Docker Hub’s `401`, confirms that the server is reachable. A `5xx` response, a connection, DNS or TLS error, or a timeout counts as a failure. A successful response proves reachability only for the chosen URL. No reverse SSH ports are published during this check.

If all configured upstreams fail, the bot blocks the switch. If only some fail, it reports the failures and offers to proceed with your confirmation. A draft with no upstreams skips the network step. The bot accepts other commands while testing. Choose “Отмена” (Cancel) to stop the draft check.

“Скачать стартовую” and “Скачать временную” download the startup and temporary configurations respectively without replacing the draft. “Скачать YAML” exports the draft with all edits, including any changes to `telegram`.

### UUID and REALITY keys

In `/config`, the “UUID и ключи” (UUID and keys) button requests a single-use confirmation valid for 90 seconds. The bot sends a new UUID, a REALITY key pair and a `shortId` to your private chat. The draft and active settings stay unchanged. Only the server needs the private key.

To keep secrets out of Telegram, generate them locally with `retr uuid` and `retr reality-keypair`. Keep them out of chat and avoid exporting configurations containing them through the bot.

### Trial and rollback

If Doctor allows the switch, choose a launch mode within 90 seconds. That choice confirms the switch once. Editing the draft or switching the running configuration requires a fresh check. The first line of bot messages indicates when a temporary configuration is active. During a trial the bot also shows the time remaining.

- **“До перезапуска” (Until restart)** applies the configuration without a timer. You can apply another draft or restore the startup settings.
- **“С откатом через 300 с” (Roll back after 300 seconds)** starts the timer once the services have started successfully. The number of seconds depends on `rollbackTimeout`. This option requires an active configuration. Finish the trial before applying another draft.
- **“Оставить конфигурацию” (Keep configuration)** cancels the timer. The settings remain temporary and live only in memory.
- **“Откатить сейчас” (Roll back now)** restores the previous working configuration after confirmation. The same rollback happens automatically when the timer expires, even if Telegram is unavailable. For example, if temporary configuration A was running before a timed trial of B, rollback restores A.

Long switches run in the background. The bot stays responsive and sends the result separately. Only one switch can run at a time. When the timer expires, the bot sends the result to the administrator who started the trial. If the previous temporary configuration fails to start during rollback, Retriever tries the startup settings. If recovery fails, check `/config` for the current state.

### What changes when you apply a draft

During a trial, the bot keeps all startup `telegram` settings, upstreams and DNS. This lets you roll back even if the new route fails. The check button also validates the draft for a standalone deployment. A file with `transport: upstreams` must include at least one upstream for the bot. Loading a file expands `${NAME}` expressions as environment variables again.

Before enabling a site, make sure `http.site.directory` contains only public files. Administrators can change ports and access rules, launch a proxy or publish static files with the permissions of the Retriever process. Every administrator can download the settings after you apply them.

Retriever validates the configuration before stopping services. Once validation succeeds, it replaces all services except the bot. Active connections close and statistics reset. If startup fails, Retriever tries to restore the previous set of services. If that also fails, the bot remains available to correct the settings.

To revert, open `/config`, choose “Вернуть стартовую” (Restore startup configuration) and confirm. Restarting the process discards temporary settings and drafts and reloads the startup settings. The bot leaves the original YAML file untouched. Services retain their normal on-disk data, including mirror and ACME caches, according to their respective storage policies.
