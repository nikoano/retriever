# Managing Retriever from Telegram

[English](telegram.md) · [Русский](../telegram.md) · [简体中文](../zh-CN/telegram.md)

The optional bot runs inside Retriever. Omit the `telegram` section to keep it disabled. It uses [getUpdates long polling](https://core.telegram.org/bots/api#getupdates) and needs no inbound port. Only one Retriever process should poll a given token. Disable the bot’s webhook. One bot on a [Hub](management.md) can monitor multiple instances.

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
- The default `transport: upstreams` requires at least one [upstream](configuration.md). Without `via`, the bot contacts `api.telegram.org` through upstreams in declaration order. Use `telegram.via` for a separate order. For example, `via: [fi, de]` selects only `fi` and then `de` from the startup configuration. Each name must exist and appear only once. The `transport: direct` mode connects directly and does not accept `via`.
- One bot manages all listeners in the process. SSH connections to Telegram use a separate pool without reverse forwards. Applying a temporary draft keeps the bot’s route in place.
- `notifications` defaults to false. Other services keep running when Telegram is unavailable. The bot retries with a delay of up to 60 seconds.
- `doctorUrl` sets the HTTPS address used to test the draft’s upstreams. The default is `https://registry-1.docker.io/v2/`. Choose an address reachable through the upstreams under test. The URL must have no username, password, query or fragment.
- `rollbackTimeout` sets the trial duration. It defaults to `5m` and must be at least `1s`. Each time you apply a draft, choose whether to enable the timer.

> **Every administrator can retrieve all configuration secrets and restart services.** Exports of the startup configuration, the temporary configuration and drafts include passwords, tokens and inline keys in full. Telegram receives the values and files you send. They can remain in the chat history after Retriever restarts. Each export, application or manual rollback requires a separate one-time confirmation within 90 seconds.

## Menu and diagnostics

`check` validates configuration syntax without contacting Telegram. Once `run` starts, open a private chat with the bot. Its only text commands are `/start` and `/menu`. Both open the main menu with the Retriever version, uptime and traffic counters. The bot uses Russian for menus and reports.

Use the buttons below the message to navigate. The bot updates the same message as you switch sections. Tap **Назад** (Back) to return to the previous section or **Главное меню** (Main menu) to start over. Files, notifications and results of background operations arrive as separate messages.

When the wizard prompts for a value or a YAML document, it treats the entire message as input, including lines starting with `/`. This also applies to `/start` and `/menu`. Tap **Отмена** (Cancel) to stop entering data.

| Button | Purpose |
|---|---|
| Экземпляры | Latest client reports and available actions. Requires a Hub |
| Статистика | Overall connection, error, traffic, cache and DNS counters, active UDP associations, datagrams and bytes in each direction, plus process memory |
| Входы | Listener names, protocols, addresses, `via` chains, connections, errors and traffic |
| Диагностика | Domain and route check |
| SmartDNS | [SmartDNS rules](smart-dns.md) and refresh status |
| SmartDNS → Источники | Checks, changes and errors for each [source](routing.md) and GeoIP |
| DNS | Query statistics and resolver status |
| Выходы | Upstream names, protocols, status, connection attempts, errors, traffic and [SSH pools](ssh.md). Handshakes, queue, disconnects, failures, RTT and channel opening time |
| Зеркало | Mirror address, cache usage and hits |
| Сертификаты | Expiry dates from certificate files and the ACME cache |
| Настройки | Settings, configuration editor, YAML export and temporary changes |
| QR-код | Choose an upstream from your draft to share as a QR code |

**Входы** (Listeners) and **Выходы** (Upstreams) show four entries per page. Buttons refresh the page or move to the next or previous one. The read-only [dashboard](dashboard.md) also shows listeners, upstreams and individual SSH sessions.

**SmartDNS → Источники** (Sources) shows six entries per page. Each file or URL is identified by its route and its position in the configuration. A dash means that the date is unknown. A recent successful check does not imply a recent content change.

Diagnostics use the SmartDNS chain if present, otherwise the mirror chain. If both services are disabled, diagnostics use the full upstream list. Run Doctor to check all listener routes in the draft.

Tap **Диагностика** (Diagnostics) and send a domain name or an HTTP(S) URL. When the bot is not waiting for other input, you can send a domain such as `example.org` directly in the chat. Only the hostname is used from a URL. Retriever checks DNS, a TLS connection to a public IP on TCP 443 and a `HEAD /` response. A reachable website may return 401 or 405. For SmartDNS the bot reports the overall route and the matching rule for each listed IP. A single address that requires proxying selects `proxy` for the domain. If the TLS check fails, the bot tries a separate address lookup. Results reflect connectivity from the server. A client device may see a different result.

The report identifies the IP that completed the TLS handshake. For a `proxy` route, only IPs eligible for SNI forwarding are tried. A `direct` address on a fallback exit cannot confirm a `proxy` route. Telegram, list refreshes and GeoIP downloads do not change client dial counters or the last client dial result.

Manual refreshes run in the background. The bot keeps responding to button presses, prevents concurrent manual runs and sends the result to the requesting administrator. List and GeoIP downloads have separate network timeouts of 30 and 90 seconds respectively.

Use the buttons to refresh lists and GeoIP data, clear the DNS cache, delete completed mirror cache entries or reconnect SSH. The last two actions require one-time confirmation within 90 seconds. Reconnecting may interrupt active connections. The confirmation names the SSH upstream. Reopen **Выходы** after applying or reverting a configuration. Earlier reconnect buttons and confirmations expire.

When notifications are enabled, the bot checks the latest outbound connection results, reverse SSH port readiness, list and GeoIP updates, certificate availability and the seven-day expiry threshold once a minute. It reports state changes and recovery of Telegram connectivity. Delivery depends on Telegram being reachable. Statistics and confirmations live in memory. A restart skips queued messages and invalidates old buttons. If Telegram is temporarily unavailable, the bot keeps the latest change to each warning in memory. Long lists of local alerts are split into messages. After a failure delivery resumes with the unsent part.

When [Retriever Desktop](../../desktop/README.en.md) detects a wake from sleep or a change in IP addresses, the bot resumes `getUpdates` at the previous offset. The active configuration, drafts and commands in progress are retained. Desktop may miss a network change if the IP addresses stay the same.

Keep the token in an environment secret. Avoid sending links with passwords or secret parameters even for diagnostics. Telegram receives the entire original message.

## Multiple instances in one bot

Configure the [Hub and agents](management.md). For centralized monitoring, only the Hub needs a `telegram` section. Keep the bot token off the clients. Hub administrators receive reports and alerts in private chats.

In the main menu, tap **Экземпляры** (Instances). The Hub’s own counters appear at the top. A separate total includes the last report from each agent across all pages, including stale reports. These snapshots may cover different periods. A connection can contribute to both the client and the server counters.

Select a client by name. Its card shows the status, report age, version, OS, uptime, traffic, CPU, RSS, DNS, UDP and cache. Transfer rate charts appear once there are multiple samples in the hour ending at the last report. The buttons open listeners, upstreams, SSH sessions and certificates. **Обновить** (Refresh) reads the Hub’s latest data without polling the client. Before the first report the card shows only the waiting state.

The default `monitor` role only allows viewing reports. Open **Управление клиентом** (Manage client) in the client summary once the Hub has a recent report and permissions from an Agent that allows management. Set `management.agent.role` on the client itself. All Hub bot administrators have the permissions granted by the client.

- `diagnostics` enables **Проверить выходы · Doctor** (Check upstreams) and **Проверить маршрут** (Check route). For the latter, send a public domain name such as `example.org`, without a path. The selected client runs the check.
- `control` also enables **Переподключить SSH** (Reconnect SSH) and **Управление входами** (Manage listeners). Select an SSH upstream or a listener by name. Verify the client and the action before confirming.
- `admin` also enables **Пробные профили** (Trial profiles) and restoring the startup configuration. The client defines its profiles locally in `management.agent.profiles`. Select a profile by name and confirm the trial. After it starts, tap **Обновить** (Refresh), choose **Оставить пробный профиль** (Keep trial profile) or **Откатить пробный профиль** (Roll back trial profile) and confirm. If the client does not receive the keep command before `management.agent.rollbackTimeout` expires, it initiates rollback locally. Changes stay in memory.

Omit `allowControl`, or specify `false` for `monitor` and `true` for other roles. Setting it to `true` alone does not grant access without an explicit role. Each entry under `management.agent.profiles` is a named, complete YAML configuration of services without the `management` and `telegram` sections. The client rollback timer ranges from 30 seconds to 1 hour (default 5 minutes) and must span at least three `management.agent.pollInterval` periods (default 15 seconds).

Action buttons, domain prompts and confirmations expire after 90 seconds in the current chat. Reopen **Экземпляры** after a configuration change or client restart. A queued status means the Hub accepted the job. The client picks it up on its next poll. Tap **Обновить** to view the latest job and response. If the job timed out after delivery, check the client state before retrying.

The main menu’s **Диагностика** (Diagnostics) and **Настройки** (Settings) sections and the YAML export apply to the Hub itself. The client card cannot retrieve the agent configuration or run operating system commands. The Hub’s own YAML export may include its configured tokens. The [web dashboard](dashboard.md) remains read-only.

With `telegram.notifications: true`, the bot checks client status once per minute. It reports a disconnection or recovery after two consecutive checks confirm it. The initial state and stale reports alone do not trigger alerts. Idle clients count as available.

## Testing a configuration on the server

In the main menu, tap **Настройки** (Settings). Each administrator has a separate draft in memory. Edits affect only that draft. Applying a draft changes the entire Retriever instance.

1. Choose “Создать” for an empty draft, “Из стартовой” to copy the startup configuration or “Из временной” to copy the active temporary configuration. Use “Мой черновик” to resume editing. For CLI launches, the startup configuration combines YAML, environment variables and command-line overrides. File references remain paths. The export does not include the referenced files.
2. Choose “Шаблоны” (Templates) for SOCKS5, HTTPS with a website, VLESS over TLS or REALITY, SSH and tunnels, SmartDNS, the mirror or Telegram. The wizard asks for each value in turn. A template replaces the entire draft. Use the buttons to edit nested fields, add or delete list items and replace individual sections with YAML fragments.
3. To load a complete document, choose “Импорт YAML” (Import YAML) and send text or a file up to 1 MiB. Use a single YAML document with a top-level mapping, unique keys and at most 24 levels of nesting. The bot treats `${NAME}` in chat input as literal text. Retriever expands server environment variables only during normal startup.
4. For manual deployment, select “Скачать YAML” (Download YAML). To test on this server, select “Применить” (Apply). The bot always runs Doctor before asking for confirmation.

While filling in a template, tap **Назад** (Back) to change your previous answer. At the first question it returns to the template list. **Отмена** (Cancel) stops the wizard and leaves the previous draft intact. In the editor, **К началу** opens the root of your draft. Tap **Назад** there to return to settings.

For multiple ports, choose [“Несколько SOCKS5 через SSH” (Multiple SOCKS5 listeners over SSH)](../../examples/configs/multi-ssh.yaml) or [“Несколько входов и туннель” (Multiple listeners and a tunnel)](../../examples/configs/multi-mixed.yaml). Set `type` first for each `listeners` and `upstreams` item to see relevant field suggestions. The exported draft includes Telegram settings entered in the template. The bot keeps its startup settings during a trial.

For an [SSH upstream](ssh.md), select `type: ssh`, then “＋ Поле” (Add field). Set either `privateKey` (a path on the machine running Retriever) or `privateKeyContent` (the key itself). For an encrypted key, add `privateKeyPassphrase` using “Ввести значение” (Enter value). The wizard preserves spaces and treats even `true` and digits as text. The passphrase stays in the chat and appears in YAML exports.

To use an SSH agent, remove these fields, select `agent` and press “Да (true)”. The Retriever process must have access to the agent. Disable or remove `agent` to switch back to a key. Both methods require server host key verification. Run Doctor to test the connection using the agent.

For a [dedicated source](sources.md), open `mirror → sources`, choose a format and add a named field. Set `url`, either `host` or `port`, and `auth.mode`. For `helm` and `fixed`, replace the URL string with a YAML fragment. Checking a draft neither publishes a package nor verifies write access. YAML exports include service tokens.

### Checking a draft

- **“Проверить” (Check)** validates settings and files for temporary and standalone use. It skips port and remote connectivity checks.
- **“Doctor”** runs the network check on demand. The bot reports upstream results and the first available upstream for each route. Active services continue running.
- **“Применить” (Apply)** runs Doctor again on every attempt, even after a successful manual check. The switch waits for both the check and your confirmation.

Doctor checks each `turnUdp` session up to the Retriever receiver even without `upstreams`. An unreachable receiver blocks Apply. The probe sends no payload to the final UDP service. When an application includes a meeting adapter, Doctor and Apply may request a meeting session. Checking a draft remains local.

Like `retr doctor`, the bot establishes TLS and sends `HEAD` to the configured URL through each upstream independently. It checks each upstream once per applicable name resolution context (`proxy`, `mirror`, `SmartDNS`). Up to eight checks run concurrently with a 30-second timeout per check. A `4xx` response, including Docker Hub’s `401`, confirms that the server is reachable. A `5xx` response, a connection, DNS or TLS error, or a timeout counts as a failure. A successful response proves reachability only for the chosen URL. No reverse SSH ports are published during this check.

Every listener that needs an upstream must have at least one working option in its own chain. For example, if `de` fails, a route with `[de, fi]` can still use `fi`. However, if another port is pinned to `[de]`, the bot blocks the entire switch. If some checks fail but every route still has a working upstream, the bot offers to proceed with your confirmation. If all configured upstreams fail, the bot blocks the switch. A draft with no upstreams skips the network step. The menu remains available during the check. Choose “Отмена” (Cancel) to stop the draft check.

“Скачать стартовую” and “Скачать временную” download the startup and temporary configurations respectively without replacing the draft. “Скачать YAML” exports the draft with all edits, including any changes to `telegram`.

If startup fails, the local bot reports the cause and rollback result. A busy port message identifies the listener type and address. Messages omit file paths and YAML contents.

### Telegram WEB

Under **Настройки → Создать → Шаблоны → Telegram WEB**, the wizard asks for the domain, TLS, site, transport, upstream and limits. The [template](configuration.md#telegram-web) uses a listener on TCP 443 with a key named `main` and an automatically generated `dd` secret. SSH requires server paths to the private key and `known_hosts`. Other upstreams can be selected in the draft using `via`. Additional keys belong in the server configuration under `keys`. Secrets entered manually remain in chat history.

Under **Настройки → Telegram WEB · доступы**, administrators select a running listener and a named key. The details show sessions, unique IP count, traffic in both directions and last use. Disabling a key after confirmation closes its sessions until it is re-enabled or Retriever restarts. YAML remains unchanged. Permanent revocation requires removing the key from the server configuration.

For enabled keys, **Ссылка и QR-код** requests confirmation within 90 seconds and sends a PNG in the administrator’s private chat. The `tg://webproxy` link with its secret remains in the caption. Links up to 256 characters also have a [copy button](https://core.telegram.org/bots/api#copytextbutton). Until a draft is applied the bot uses the current configuration.

### Sharing a connection by QR code

1. In **Настройки** (Settings), create or import a draft with an `upstreams` section. To copy an existing configuration, select **Из стартовой** (startup) or **Из временной** (temporary). The copy replaces your draft.
2. Tap **QR-код** (QR code) at the root of your draft or in the main menu. Pick an upstream by number, protocol and address. Editing the draft invalidates previous selection buttons.
3. Confirm within 90 seconds. The bot sends a PNG file encoding a `retriever://` link to your private chat. Check the server address before saving on another device.

**Anyone with the file can read the credentials.** The QR code may include a password, UUID or SSH private key. Telegram receives the file and may retain it in chat history. QR generation does not read files or expand variables. Copies of the startup configuration already contain expanded environment values.

Each code transfers a single SOCKS5, HTTP(S), VLESS or SSH upstream. SSH requires an unencrypted `privateKeyContent` and an explicit `serverHostKey`. The bot reports if the link is too large for a QR code. Service settings, Agent permissions and Hub tokens are excluded. Generating a QR code does not apply the draft or request remote client configurations. Configure [`httpsRelay`](configuration.md#httpsrelay) on the upstream. The connection label includes the relay address and any pinned IP. The QR code includes the password. Connections with `caFile` cannot be shared by QR.

A [turnRelay](configuration.md#turnrelay) link or QR code includes the client private key and the stored TURN password or meeting invitation. Set `provider` and `meetingLink` together. Use your own invitation and remember that Telegram can retain it in chat history. Profiles with `caFile` cannot be transferred.

### UUID and REALITY keys

In **Настройки** (Settings), the “UUID и ключи” (UUID and keys) button requests a single-use confirmation valid for 90 seconds. The bot sends a new UUID, a REALITY key pair and a `shortId` to your private chat. The draft and active settings stay unchanged. Only the server needs the private key.

To keep secrets out of Telegram, generate them locally with `retr uuid` and `retr reality-keypair`. Keep them out of chat and avoid exporting configurations containing them through the bot.

### Trial and rollback

If Doctor allows the switch, choose a launch mode within 90 seconds. That choice confirms the switch once. Editing the draft or switching the running configuration requires a fresh check. The first line of bot messages indicates when a temporary configuration is active. During a trial the bot also shows the time remaining.

- **“До перезапуска” (Until restart)** applies the configuration without a timer. You can apply another draft or restore the startup settings if available.
- **“С откатом через 300 с” (Roll back after 300 seconds)** starts the timer once the services have started successfully. The number of seconds depends on `rollbackTimeout`. This option requires an active configuration. Finish the trial before applying another draft.
- **“Оставить конфигурацию” (Keep configuration)** cancels the timer. The settings remain temporary and live only in memory.
- **“Откатить сейчас” (Roll back now)** restores the previous working configuration after confirmation. The same rollback happens automatically when the timer expires, even if Telegram is unavailable. For example, if temporary configuration A was running before a timed trial of B, rollback restores A.

Long switches run in the background. The bot stays responsive and sends the result separately. Only one switch can run at a time. When the timer expires, the bot sends the result to the administrator who started the trial. If the previous temporary configuration fails to start during rollback, Retriever tries the startup settings if available. If recovery fails, check **Настройки** for the current state.

### What changes when you apply a draft

Applying a draft through Telegram, with or without a timer, keeps the current `telegram` section and the bot’s own route, including upstreams and DNS. A draft cannot change the token or administrators. You can request rollback over the existing connection even if the new service route fails. The check button also validates the draft for a standalone deployment. A file with `transport: upstreams` must include at least one upstream for the bot. Loading a file expands `${NAME}` expressions as environment variables again.

When Desktop saves and applies a permanent profile, it evaluates the bot’s route again. If DNS or the selected upstreams change, including their SSH key settings, the bot restarts with the new route. Restarting the bot discards its drafts and pending confirmations.

When a Desktop trial uses the same `telegram` section as the original profile, the bot keeps the original route. If there is no original profile or the `telegram` section differs, the trial bot uses its own route. It cannot copy, download or restore the original settings. The “Из стартовой”, “Скачать стартовую” and “Вернуть стартовую” buttons are hidden.

Before confirmation, the bot warns about a public site or an external SOCKS5 listener or dashboard without a password. When using `site.directory`, make sure it contains only public files. Administrators can change ports and access rules, launch a proxy or publish static files with the permissions of the Retriever process. Every administrator can download the settings after you apply them.

Retriever validates the configuration before switching. Outside the groups being restarted, unchanged routes and SSH pools stay in service and retain their active connections and counters. Modified or removed listeners close their connections. Changing the upstreams in `via`, their order or their settings also changes the route. Changing any listener on a [shared TLS port](configuration.md#shared-tls-port) restarts the group and closes all its connections. The `dashboard` and `metrics` ports reopen on configuration changes. If startup fails, Retriever tries to restore the previous settings. If that also fails, use the bot to correct the settings.

If the startup configuration is available, open **Настройки**, choose “Вернуть стартовую” (Restore startup configuration) and confirm. Restarting the process discards temporary settings and drafts and reloads the startup settings. The bot leaves the original YAML file untouched. Services retain their normal on-disk data, including mirror and ACME caches, according to their respective storage policies.
