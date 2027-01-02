# Configuring Retriever

[English](configuration.md) · [Русский](../configuration.md) · [简体中文](../zh-CN/configuration.md)

The [configuration examples](../../examples/configs/README.en.md) include a complete YAML file and a list of environment variables for each scenario. Run the commands in this guide from the repository root.

## Commands

```sh
retriever licenses
retriever generate-config
retriever generate-schema
retriever uuid
retriever reality-keypair
retriever turn-keypair
retriever check --config examples/configs/socks.yaml
retriever run --config examples/configs/socks.yaml
retriever health --config examples/configs/socks.yaml
retriever doctor --config examples/configs/socks.yaml --url https://repo.maven.apache.org/maven2/
```

- `licenses` prints the license notices included in the binary.
- `generate-config` prints a minimal YAML configuration for a local SOCKS5 proxy.
- `generate-schema` prints a [JSON Schema](#json-schema) for YAML editors.
- `uuid` generates a random version 4 UUID. `reality-keypair` prints a key pair and short ID for [REALITY](vless.md). Only the server needs the private key.
- `turn-keypair` generates an Ed25519 key pair for one end of a [TURN tunnel](#turnrelay).
- `check` validates the configuration, key files, certificates and SSH host key entries, including those in trial profiles under `management.agent.profiles`. It checks the `target` format for [SSH remote port forwarding](ssh.md#remote-port-forwarding) and rejects an empty directory path for [GeoIP downloads](routing.md#geoip). Extra fields with `type: direct` or `tls.mode: off` are rejected. The command makes no network connections.
- `run` starts all configured services in a single process. Send SIGTERM or press Ctrl+C to [shut it down gracefully](#graceful-shutdown).
- `tun` opens an [existing TUN device on Linux](tun.md) and uses the selected listeners' routes without starting local proxies.
- `health` checks for listening sockets at the configured TCP addresses. It needs access to `/proc/self/net/tcp` or `/proc/self/net/tcp6` in the same Linux network namespace as `retriever run`. The check opens no client connections and leaves traffic and error counters unchanged. Verify SmartDNS answers and certificates separately. If the local bot is off and the Agent is disabled or uses `monitor`, this includes every additional `port` configured for [mirror sources](sources.md). The check fails if any of these ports has no listening socket. A source using `host` shares the main port. For [TURN listeners](#turnrelay), it checks UDP ports through `/proc/self/net/udp` and `/proc/self/net/udp6`.
- For [remote port forwarding](ssh.md#remote-port-forwarding), `health` also checks SSH sessions and registration of all remote ports. This works even without local listeners. Use the same configuration and UID as the service.
- With the local bot enabled or an Agent role above `monitor`, run `health` with the startup configuration and service UID. It queries the local management socket for readiness of the active configuration and remote forwards. It skips startup ports because temporary services may use different ports.
- `doctor` probes every upstream with HTTPS HEAD. The default URL is `https://registry-1.docker.io/v2/`. A 401 response confirms Docker Hub is reachable. A 5xx response counts as an error. For another endpoint, pass `--url` with an HTTPS URL containing no secrets. An upstream shared by a proxy, the mirror and SmartDNS is tested separately for each applicable [DNS policy](#dns). The report shows the upstream names and the first working upstream on each route. The CLI exits with an error on any failed check, even if a backup works. The command does not test inbound client requests.

After a host installation, you can use `retr` in place of `retriever` if the installer could create the symlink. See the [installation guide](install.md).

## Settings

Specify the YAML file with `-c`, `--config` or the `RETR_CONFIG` environment variable. All settings can also come from the environment. Enable listeners through `listeners` or individual top-level service sections. Routes using upstreams require an explicit `upstreams` list. The [`turnUdp` and `turnServer`](#turnrelay) listeners work without it.

### JSON Schema

Run `generate-schema` with no arguments to print the JSON Schema (Draft 2020-12) to standard output. The command does not read your configuration or secrets. To save the schema next to `config.yaml`, run this command in the directory containing the file.

```sh
retriever generate-schema > retriever.schema.json
```

In VS Code with the [YAML extension](https://marketplace.visualstudio.com/items?itemName=redhat.vscode-yaml), add this comment as the first line of `config.yaml`. The path is relative to the YAML file.

```yaml
# yaml-language-server: $schema=./retriever.schema.json
```

The editor suggests field names and values for both `listeners` and individual service sections such as `socks`, `http` and `mirror`. The schema checks types and some incompatible combinations. Regenerate it when you upgrade Retriever. Before starting the service, run the final check from its working directory with the required environment variables set. This checks key files, TLS settings and conflicting addresses within the configuration.

```sh
retriever check -c config.yaml
```

### Environment variables and CLI

```sh
RETR_SOCKS__LISTEN=127.0.0.1:1080 \
RETR_UPSTREAMS='[{type: direct}]' \
retriever run
```

In environment variable names, a double underscore separates fields and a single underscore separates words in a camelCase field name. For example, `RETR_MIRROR__PUBLIC_URL` maps to `mirror.publicUrl`. YAML strings support `${NAME}` substitutions. Use variables without the `RETR_` prefix for substitutions. Retriever reports an error if a referenced variable is missing.

Retriever first processes the YAML file and its substitutions. It then applies `RETR_*` environment variables, followed by `--set path=value` and explicit CLI flags. An override replaces an entire array. Other processes may be able to read command-line arguments, so use protected files or environment secrets for passwords.

Individual environment fields take precedence over whole sections. For example, `RETR_SOCKS__LISTEN` overrides the address in `RETR_SOCKS`. Values of `RETR_*` settings must be UTF-8.

Inside `RETR_UPSTREAMS`, Retriever expands `${NAME}` in the SSH fields `privateKeyContent`, `privateKeyPassphrase`, `knownHostsContent` and `serverHostKey` after parsing the list. Inside `RETR_SERVER` it does so for `hostKeyContent` and `authorizedKeysContent`. Direct values of `RETR_SERVER__HOST_KEY_CONTENT` and `RETR_SERVER__AUTHORIZED_KEYS_CONTENT` are read as plain text with line breaks. See [SSH keys](ssh.md#keys-in-yaml-and-environment-variables). In `RETR_LISTENERS`, variable expansion after list parsing applies to `auth.password` and the SSH server fields `hostKeyContent` and `authorizedKeysContent`.

After parsing `RETR_LISTENERS` or `RETR_UPSTREAMS`, Retriever expands variables throughout [`turnRelay`](#turnrelay). This also applies to the `turnServer` listener fields `privateKeyContent` and `publicKey`. Pass the variables from the [example](../../examples/configs/README.en.md#turn) to the process or container.

In `RETR_MIRROR` and `RETR_MIRROR__SOURCES`, Retriever expands `${NAME}` after parsing the YAML. In `RETR_LISTENERS`, this also applies to the mirror's nested `sources` section. You can set credentials individually. For instance, `RETR_MIRROR__SOURCES__NPM__TEAM__AUTH__TOKEN` corresponds to `mirror.sources.npm.team.auth.token`. The [combined example](../../examples/values.yaml) only needs variables from enabled blocks.

### Temporary settings through Telegram

Use the [bot wizard](telegram.md) to build a configuration with buttons or import YAML. Applying or reverting changes preserves connections on unchanged routes outside the groups being restarted. Changed listeners restart, as do listeners that depend on a changed upstream. Changing a listener on a [shared TLS port](#shared-tls-port) restarts the entire group. Administrative ports are refreshed at every switch. Temporary settings stay in memory until you revert or restart the process. Keep only public files in a custom site directory.

In a private chat, use Doctor to test the draft upstreams. The bot repeats this check before each application. Set the probe URL and optional trial length at startup with `telegram.doctorUrl` and `telegram.rollbackTimeout`. They default to `https://registry-1.docker.io/v2/` and `5m`. Canceling the timer keeps the trial in memory.

The bot blocks a draft if any listener has no working upstream on its route. If a probe fails but every listener still has a working route, you can confirm the switch.

The bot can have its own upstream order, for example `telegram.via: [fi, de]`. With `transport: upstreams`, omitting `via` selects the entire list. Do not combine `transport: direct` with `via`. The bot keeps the startup `telegram` section and route, including a separate management SSH pool. A broken route in the draft does not disconnect the bot.

After a separate confirmation, the bot exports the complete YAML for the startup configuration, temporary settings or a draft. Telegram receives passwords, tokens and inline keys in plain text. File paths remain paths.

### Graceful shutdown

On SIGTERM or Ctrl+C, Retriever stops accepting new connections, closes idle HTTP keep-alive connections, and gives active transfers time to finish, including transfers over SSH channels. By default, Retriever waits up to 30 seconds before closing any remaining connections. A second SIGTERM or Ctrl+C ends the wait immediately.

Set the timeout with the top-level YAML field `shutdownTimeout`, the `RETR_SHUTDOWN_TIMEOUT` environment variable, or the `--shutdown-timeout` option on `run`, `check`, `health`, and `doctor`. Use `30s` for the default timeout or `0s` for immediate shutdown. A service manager or container runtime must allow more time than this before forcibly stopping the process.

## Listeners and upstreams

### Multiple ports in one process

In this example, the SOCKS5 listener on 1081 only uses `de` and the one on 1082 only uses `fi`. HTTP on 3128 uses `de` first, then tries `fi` if the connection fails. Each named SSH upstream owns a dynamic pool. SOCKS5 on 1081 and HTTP on 3128 share the `de` pool. If `de` fails, port 1081 cannot switch to Finland.

```yaml
upstreams:
  - {name: de, type: ssh, host: de.example.org, username: relay, privateKey: /run/keys/client, knownHosts: /run/keys/known_hosts}
  - {name: fi, type: ssh, host: fi.example.org, username: relay, privateKey: /run/keys/client, knownHosts: /run/keys/known_hosts}
listeners:
  - {name: socks-de, type: socks5, listen: '127.0.0.1:1081', via: [de]}
  - {name: socks-fi, type: socks5, listen: '127.0.0.1:1082', via: [fi]}
  - {name: http-auto, type: http, listen: '127.0.0.1:3128', via: [de, fi]}
dashboard:
  listen: 127.0.0.1:9091
metrics:
  listen: 127.0.0.1:9090
```

See the complete examples for [four SSH servers with failover and Telegram](../../examples/configs/multi-ssh.yaml) and [SOCKS5, HTTP, HTTPS and a TCP tunnel](../../examples/configs/multi-mixed.yaml).

- Each entry in `listeners` provides a `name`, `type` and listener settings. For proxies and tunnels, specify `listen`. Listener names must be unique among listeners, and upstream names among upstreams. Use 1–64 characters from `A–Z`, `a–z`, `0–9`, `-`, `_` and `.`. An unnamed upstream uses its one-based position as its name, for example `via: ['1']`.
- You can configure multiple `socks5`, `http`, `mixed`, `https`, `telegramWeb`, `vless` and `tunnel` listeners. `https` requires TLS. One `mirror` and one `smartDns` are allowed per process. A listener of type `ssh` runs an SSH server and does not accept `via`. Define remote forwards on the corresponding SSH upstream under `reverse`.
- `via` lists the allowed upstreams in the order to try them. Entries in `listeners` that can choose from multiple upstreams must set it. With a single upstream the field is optional. Empty lists, unknown names and duplicate entries in `via` are invalid. Direct access requires a `direct` upstream on the selected route.
- You can combine `listeners` with top-level `socks`, `http`, `vless`, `mirror`, `smartDns`, `server` and `tunnels`. Without `via`, each such section that uses outbound connections follows the full list in declaration order. The default listener name is the section name. Tunnel names default to `tunnel-1`, `tunnel-2` and so on.

A `type: mixed` listener accepts SOCKS5 and HTTP on one TCP port. For port 7890 in the example below, use either `socks5h://127.0.0.1:7890` or `http://127.0.0.1:7890`. Clients use HTTP CONNECT for HTTPS destinations. Both protocols share `via` and `auth`. Outside loopback, set both `auth.username` and `auth.password`. The `udp: true` setting enables UDP ASSOCIATE for SOCKS5 only. This listener does not support TLS to the proxy itself or `site`.

```yaml
listeners:
  - {name: apps, type: mixed, listen: '127.0.0.1:7890', via: [local]}
upstreams:
  - {name: local, type: direct}
```

### Shorthand

```yaml
socks:
  listen: 127.0.0.1:1080
http:
  listen: 127.0.0.1:3128
  auth:
    username: user
    password: ${HTTP_PASSWORD}
tunnels:
  - listen: 127.0.0.1:15432
    target: db.example.org:5432
upstreams:
  - type: socks5
    address: proxy.example.org:1080
    auth:
      username: user
      password: ${UPSTREAM_PASSWORD}
  - type: https
    address: backup.example.org:443
```

`listen` specifies an IP address and a port. A loopback SOCKS5 listener without an `auth` section accepts clients without a password. For authentication, set both `auth.username` and `auth.password`. On a non-loopback address, anonymous SOCKS5 requires an explicit `auth: {enabled: false}` with no credentials. Expose that port only on a trusted network and restrict access with network rules. SOCKS5 sends usernames and passwords in plaintext.

SOCKS5 supports TCP CONNECT and optional [UDP ASSOCIATE](udp.md). Set `udp: true` separately on each listener needing UDP. Its route must contain at least one `direct` upstream or `socks5` upstream without `httpsRelay`. Only these upstreams on this route are used for UDP. The HTTP proxy accepts absolute HTTP URLs and CONNECT tunnels. Non-loopback HTTP and HTTPS listeners require both username and password.

A client of either proxy can connect to any address the selected upstream can reach. Limit access to trusted clients. Restrict access to plain SOCKS5 and unencrypted HTTP at the network level. Anyone who can reach the listening port of a local TCP tunnel can connect to its fixed destination.

The `socks5`, `http` and `https` upstream types take an `address` and an optional `auth` section. With `https`, TLS protects the connection to the HTTP proxy. See the [SSH guide](ssh.md) for `ssh`. Use `type: direct` to allow direct connections.

If a connection fails, Retriever tries the next upstream on the route. If the TCP connection to an HTTP, HTTPS, SOCKS5 or VLESS proxy fails, Retriever skips that upstream for five seconds when there is another option. Failure to connect to a specific destination leaves the order unchanged for other requests. The SSH pool manages its own reconnections.

Retriever retries on a new request. Repository responses such as 401 and 404 do not trigger failover. Existing streams stay on their original upstream. The client must retry interrupted downloads.

### Shared TLS port

The [five-hostname example](../../examples/configs/shared-sni.yaml) runs two Telegram WEB listeners, an HTTPS proxy, a mirror and SmartDNS on `0.0.0.0:443` in one process. An [environment file](../../examples/configs/shared-sni.env) is also available. Retriever groups listeners automatically when both their IP address and port match. For example, `127.0.0.1:443` and `0.0.0.0:443` overlap and cannot form a group.

The client sends the server name in the TLS ClientHello (SNI). Each name on this address must identify exactly one listener. Each listener keeps its own TLS, access and `via` settings.

| Listener | Source of the hostname |
|---|---|
| [Telegram WEB](#telegram-web) | The `domain` of each `telegramWeb` listener |
| [HTTPS proxy](https.md) | The `tls.domain` of an `http` or `https` listener with TLS. In `manual` mode, sharing a port requires this field in addition to `cert` and `key` |
| [Mirror](#mirror-and-tls) | The hostname of the HTTPS URL in `mirror.publicUrl` and all additional `host` names in [sources](sources.md) |
| [SmartDNS](smart-dns.md) | `smartDns.domain` for DoH. The example uses the same address for `smartDns.doh.listen` and `smartDns.sni.listen` |

For Telegram WEB, the mirror, DoH and [pages served by an HTTPS proxy](https.md), the HTTP hostname (`Host` or `:authority`) must match SNI. A mismatch returns HTTP 421. When using the proxy with CONNECT or an absolute URL, the destination hostname can differ from the proxy hostname.

The configured name is checked even when only one listener remains. Disabling another listener leaves its name unavailable on the remaining HTTPS proxy, even with a shared certificate. A standalone HTTPS proxy with manual TLS, no `tls.domain` and a certificate covering the IP accepts connections by IP. DoH and DoT use `smartDns.domain`. For an HTTPS mirror with a domain in `publicUrl`, clients use that name or the appropriate additional `host`. Dedicated repository ports use the main mirror name.

An exact hostname match takes priority. On `smartDns.sni.listen`, [SmartDNS rules](routing.md) apply to other names. Forwarding requires both permission to use the SNI proxy and a `proxy` route. Without rules, unknown names are rejected. Connections without SNI are always rejected on the shared port.

SmartDNS is optional. Removing `smartDns` from the example leaves four hostnames. DoT, plain DNS, extra mirror source ports and all other services require separate listening addresses. Changing a listener or group membership restarts the entire group. If DoH and SNI on one SmartDNS service use separate shared addresses, the listeners sharing either address restart together.

Automatic certificates require all five hostnames to point to the server and public TCP port 443 to pass TLS through to Retriever without terminating it. With manual certificates, each listener’s certificate must cover all its names. With the environment variables set, `retriever check -c examples/configs/shared-sni.yaml` validates the configuration.

### Telegram WEB

The `telegramWeb` listener accepts Telegram clients that support [WEB v1](https://github.com/telegramdesktop/tproxy-server/blob/master/PROTOCOL.md) over HTTPS with a WebView. For each stream Retriever reads the data center ID from the MTProxy header and connects to that DC through `via`. The [SSH example](../../examples/configs/telegram-web.yaml) requires only OpenSSH with TCP forwarding at the exit. It works independently of a separate MTProxy, the bot and SmartDNS.

In Desktop and the `retriever setup` terminal wizard, **Telegram WEB** configures a public website, TLS, transport and limits. It supports a direct connection, a new SSH upstream or existing profile upstreams. The queue on a new SSH upstream allows 512 requests. Existing pool settings are preserved. The first key defaults to the name `main`. Leaving its secret blank generates a new value.

The terminal's **Telegram WEB · доступы и QR-коды** screen shows the running process's active keys, including temporary configurations. Draft changes leave that list intact. Offline drafts provide links unless a listener with the same address and domain has a different key set. Linux restricts control to the process owner and root in the same network namespace. Tab toggles full-screen QR, C requests a clipboard copy via OSC 52, and Enter or Esc hides the credentials. The [bot](telegram.md#telegram-web) also provides a template and links.

`TG_WEB_DOMAIN` is a dedicated hostname without a scheme or port. Public TCP port 443 must reach the TLS listener. Its address can be [shared with other listeners](#shared-tls-port). With `tls.mode: auto` the certificate uses `domain`. Manual TLS requires `cert` and `key`. The `site` handler serves regular visitors. The website shares the WEB origin, so `site.directory` must contain only trusted files.

Each listener requires a nonempty `keys` list. Every key has a unique `name` of 1–48 characters and a unique `secret` consisting of `dd` and 32 hexadecimal digits. A listener-level `secret` is rejected. Moving the old value into a key entry preserves its link. Names are administrator labels. Anyone with the link `tg://webproxy?server=<domain>&secret=<full secret including dd>` can use the proxy. The link, secret and page URL containing the `bridge` parameter must stay out of logs.

With the [ENV example](../../examples/configs/telegram-web.env), the process receives the secret variables separately from `RETR_LISTENERS`. The example assumes `TG_WEB_DOMAIN`, `SSH_HOST`, `SSH_USER`, `SSH_KEY` and `SSH_KNOWN_HOSTS` are set. Secrets are generated once and stored securely. Ten links require ten entries with distinct names and secrets. Keeping the domain and secret values preserves the links when recreating the server.

```sh
export TG_WEB_SECRET_1="dd$(openssl rand -hex 16)"
export TG_WEB_SECRET_2="dd$(openssl rand -hex 16)"
retriever check -c examples/configs/telegram-web.yaml
retriever run -c examples/configs/telegram-web.yaml
```

New keys, renames and secret changes can be applied without restarting the process, including through temporary YAML in the bot and Desktop. The affected listener and its group restart. Changes survive restart when saved in the main configuration.

Desktop, the terminal and the bot can disable and re-enable a key. Disabling it immediately closes its sessions and streams, cancels incomplete request reads and invalidates its tokens. This affects every copy of a link with the same domain and secret in the same instance, including after a change to `listen`, a rename or a temporary configuration rollback. Other links keep working. **Blocks exist only in memory** until the key is enabled again or the Retriever instance restarts. Permanent revocation requires removing the entry from the main YAML. Removing the last key requires removing the listener or adding a replacement key.

Per-key statistics include WEB sessions, unique IPs at the start of active sessions, stream bytes in both directions and last use. Retransmissions do not double count traffic. Statistics reset when the process restarts.

The default `carrier: https-lanes` gives each stream a separate queue, sequence and acknowledgements. A file transfer can retry while a message passes through a different stream. Session creation requires HTTP/2 for this mode. With HTTP/1.1 or an explicit `carrier: https`, the streams share one request sequence. The mode stays fixed for the session.

The `limits` fields accept positive integers. Defaults appear in parentheses.

- `maxSessions` (16) limits concurrent sessions per listener.
- `maxPendingBootstraps` (128) limits outstanding tokens awaiting exchange. A token expires after two minutes. After exchange, a retry can only return the same live session.
- `maxStreams` (32, up to 128) limits concurrent streams per session.
- `maxOpensPerSecond` (32) limits stream openings per session in one second.

At session capacity the server returns `503` with `Retry-After`. At stream capacity only the excess stream closes. Queues also share a session memory budget. For 16 × 32 channels opening at once, the [example](../../examples/configs/telegram-web.yaml) sets `pool.maxQueue: 512` on its SSH upstream. The SSH default remains 256. The [local test](../../tests/load.en.md#telegram-web) checks reconnections and a short message during a stalled transfer.

The available `site.theme` values are `aggregates`, `timber`, `ceramics`, `native-plants` and `architectural-photo`. On Linux and macOS, `site.directory` can replace the built-in theme.

Sessions expire after two minutes without requests. Addresses for DCs 1–5 and 203 are built in. If the IPv4 connection fails for DCs 1–5, Retriever tries IPv6 through the same route. An unknown DC closes only that stream. The client needs its built-in WebView. Telegram Desktop’s external browser fallback, WSS, Middle Proxy and UDP for calls are unsupported.

### HTTPS and VLESS

[A website and an HTTPS proxy](https.md) can share a port. The `http.site` section requires `http.auth` and `http.tls.mode` set to `auto` or `manual`. Browsers can fetch files with GET and HEAD without a password. Request forwarding and CONNECT still require authentication.

Set exactly one field in `http.site`.

- `theme` selects a built-in site. Available themes are `aggregates`, `timber`, `ceramics`, `native-plants` and `architectural-photo`. Each site has pages in three languages. The [ceramics example](../../examples/configs/proxy-theme.yaml) needs no separate directory for static files.
- On Linux and macOS, `directory` points to a dedicated public directory with an `index.html` file. Windows supports only `theme`. See the [custom site example](../../examples/configs/proxy-site.yaml).

A [VLESS server](vless.md) needs its own `vless.listen` port and a secret `vless.uuid`. On the client, set `type: vless`, `address` in `host:port` format and the same `uuid` on the upstream. Retriever supports VLESS 0 over TCP. UDP and multiplexing are unavailable.

Select the same transport on both ends. For TLS, set the server’s `vless.tls` mode to `auto` or `manual`. For REALITY, configure `vless.reality` on the server and set both `reality` and `serverName` on the client upstream. To enable Vision with either transport, set `flow: xtls-rprx-vision` on both ends. Omit `flow` when Vision is off.

With standard TLS, a VLESS client can connect by IP and verify the certificate against the domain in `serverName`. For `https` and VLESS over TLS, `caFile` can point to trusted PEM root certificates. They replace the built-in roots for that upstream only. Server name verification remains enabled. REALITY does not accept `caFile`.

### httpsRelay

In Russian networks with RKN/TSPU allowlists, access to a VPN or SSH server can depend on its IP, TLS server name and protocol. See [Selectel’s analysis](https://docs.selectel.ru/dedicated/troubleshooting/tspu/). Changing DNS alone cannot reach a blocked IP. If your trusted HTTPS proxy is reachable, it can accept CONNECT and open a TCP connection to your main server.

Set `httpsRelay` on the required upstream. Omitting it leaves routing unchanged. The first server can run Retriever with [an existing certificate](../../examples/configs/proxy-tls.yaml) or [ACME](../../examples/configs/proxy-acme.yaml). Restrict access and allow CONNECT to the required port. The final VPS only needs OpenSSH with TCP forwarding. This route cannot work if the carrier blocks access to the first server. Retriever does not search for reachable servers or impersonate other domains.

```yaml
listeners:
  - {name: apps, type: mixed, listen: '127.0.0.1:7890', via: [vps]}
upstreams:
  - name: vps
    type: ssh
    host: ssh.example.org
    username: user
    privateKey: /run/keys/client
    knownHosts: /run/keys/known_hosts
    httpsRelay:
      address: edge.example.org:443
      ip: 192.0.2.61
      auth: {username: proxy, password: '${HTTPS_RELAY_PASSWORD}'}
```

- Replace the example addresses. The required `address` uses `host:port`. The optional `ip` pins the first server without a DNS lookup. In that case, specify its real DNS name in `address`. Retriever verifies the certificate against that name. Optional `caFile` replaces built-in trust roots with PEM roots for the first server only.
- The first server has separate `auth` with `username` and `password`. Inside `RETR_UPSTREAMS` the variable in `httpsRelay.auth.password` expands after list parsing. When using the [.env file](../../examples/configs/ssh-https-relay.env), also pass `HTTPS_RELAY_PASSWORD` to the process or container.
- The first server receives the final server’s hostname and port and resolves that name. SSH still verifies the final host key. HTTPS and VLESS TLS still verify the final certificate. Plain HTTP and SOCKS5 expose their credentials to the first server.
- Supported upstreams are `ssh` including reverse forwarding, `http`, `https`, `socks5` over TCP and `vless` over TLS without Vision. The relay is incompatible with `direct`, `flow` and `reality`. CONNECT does not carry UDP ASSOCIATE or QUIC. Tunnel DNS over DoH remains available.
- On failure this upstream will never retry directly. Other upstreams in `via` remain eligible. To require the relay, list only upstreams configured with `httpsRelay`. VPN pins the first server. Links and QR codes contain passwords and display both servers on import. Connections using `caFile` cannot be shared.

Check the configuration first and then test the path through both servers. Set the variables from the [example](../../examples/configs/ssh-https-relay.yaml) before running these commands.

```sh
retriever check -c examples/configs/ssh-https-relay.yaml
retriever doctor -c examples/configs/ssh-https-relay.yaml
```

### turnRelay

To forward traffic, you need two Retriever instances and a separate [TURN server](https://www.rfc-editor.org/rfc/rfc8656.html) that allows UDP traffic to your VPS. The `turnServer` receiver on the VPS always connects to its configured `target`. On the client, add `turnRelay` to an upstream for TCP or to a `turnUdp` listener to forward UDP to a single service. Define the `turnServer` and `turnUdp` endpoints in `listeners` without `via`.

#### Keys and UDP forwarding to a fixed address

1. Run `retriever turn-keypair` separately on the VPS and client. It prints `TURN_PRIVATE_KEY` (PKCS#8) and `TURN_PUBLIC_KEY` (SPKI) in unpadded base64url. Keep each private key where you generated it. Exchange public keys and verify them over a trusted channel. Both endpoints check the other party's public key during the TLS 1.3 handshake in QUIC.
2. On the VPS, set the environment variables for [turn-server.yaml](../../examples/configs/turn-server.yaml). Set `TURN_SERVER_PRIVATE_KEY` to the local private key and `TURN_CLIENT_PUBLIC_KEY` to the client's public key. The `turnServer` listener accepts traffic from the TURN server on UDP port 56000. With `protocol: udp`, set `target` to the IP and port of your UDP service, `127.0.0.1:51820` in the example. The client cannot change this destination.

```sh
retriever check -c examples/configs/turn-server.yaml
retriever run -c examples/configs/turn-server.yaml
```

3. On the client, set the environment variables for [turn-udp.yaml](../../examples/configs/turn-udp.yaml). Supply the client's private key in `TURN_CLIENT_PRIVATE_KEY` for `privateKeyContent` and the VPS public key in `TURN_SERVER_PUBLIC_KEY` for `publicKey`. In `turnRelay`, set the TURN server's `address` (`TURN_ADDRESS`, for example `turn.example.org:3478`) and its `auth.username` and `auth.password` (`TURN_USERNAME` and `TURN_PASSWORD`). Set `peer` to the IP and UDP port of the VPS receiver as seen by the TURN server (`TURN_PEER`, for example `192.0.2.10:56000`).

```sh
retriever check -c examples/configs/turn-udp.yaml
retriever doctor -c examples/configs/turn-udp.yaml
retriever run -c examples/configs/turn-udp.yaml
```

Point the application at `127.0.0.1:9000`. The `turnUdp` listener only binds to loopback. It tracks up to 32 source IP and port pairs and releases each entry after 60 seconds of inactivity. Retriever forwards UDP datagrams up to 65,507 bytes in QUIC DATAGRAM frames carrying up to 1,100 payload bytes each. It reassembles up to 16 datagrams per sender at a time. Incomplete datagrams expire after 2 seconds. To test the full path, request a response from the UDP service itself.

- `transport` applies to the connection from the client to the TURN server. Choose `udp` (default), `tcp` or `tls`. The TURN server always sends UDP to the VPS. With a DNS name in `address`, set the optional `ip` to skip DNS lookup. With `tls`, the certificate is verified against the name in `address`. Only this mode accepts a `caFile` containing trusted PEM roots for the TURN server.
- On Linux, `health` checks each listener's local UDP port through `/proc`. For `turnUdp`, `doctor` connects through TURN and waits for an acknowledgement from Retriever on the VPS without sending any datagrams to `target`. The `doctor` check does not apply to a standalone `turnServer` without upstreams.

#### SSH and other upstreams through TURN

For OpenSSH, use the same tunnel keys and TURN settings. On the VPS, the [turn-server-tcp.yaml](../../examples/configs/turn-server-tcp.yaml) receiver listens on UDP port 56000. The settings `protocol: tcp` and `target: 127.0.0.1:22` connect it to the local SSH server.

```sh
retriever check -c examples/configs/turn-server-tcp.yaml
retriever run -c examples/configs/turn-server-tcp.yaml
```

On the client, set the [SSH and TURN variables](../../examples/configs/README.en.md#turn) for [turn-ssh.yaml](../../examples/configs/turn-ssh.yaml). Applications can use SOCKS5 or HTTP on `127.0.0.1:7890`. The SSH pool and [remote port forwards](ssh.md#remote-port-forwarding) use the same tunnel. The `doctor` command checks the entire route through SSH to the HTTPS probe URL.

```sh
retriever check -c examples/configs/turn-ssh.yaml
retriever doctor -c examples/configs/turn-ssh.yaml
retriever run -c examples/configs/turn-ssh.yaml
```

- `turnRelay` works with `ssh`, `http`, `https`, `socks5` and `vless` over TLS. It is incompatible with `direct`, `httpsRelay`, `flow` and `reality`. This upstream never retries directly if TURN fails. To require TURN on the entire route, list only upstreams with `turnRelay` in `via`.
- The TURN server receives the receiver's `peer` address. The upstream address (`host` and `port` for SSH, `address` for proxies) is never sent to TURN for routing. Retriever still verifies the SSH key for the host and port or the TLS certificate for the server name. The receiver can read unencrypted HTTP and SOCKS5 traffic.
- Each QUIC connection handles up to 128 TCP streams and closes after 60 seconds with no open streams. For [SOCKS5 with UDP ASSOCIATE](udp.md#turnrelay), set `protocol: socks5` on the receiver and set `target` to the SOCKS5 proxy address.

<a id="turnrelaycredentials"></a>

#### turnRelay.meetingLink

**`check` validates the invitation format locally.** If an adapter is missing, it prints a warning to `stderr`. Exit code 0 means the configuration is valid. The CLI has no adapter with authorized access to the VK Calls or Yandex Telemost TURN servers. The `run` and `doctor` commands reject the configuration even if only a backup upstream uses an invitation. For a working route, configure [your own TURN server](#turnrelay) with `address` and `auth`.

In the [SSH example](../../examples/configs/turn-meeting.yaml), set `TURN_MEETING_LINK` to your own meeting link without a query or fragment. The link must match the selected `provider`.

| `provider` | `meetingLink` format |
|---|---|
| `vk` | `https://vk.com/call/join/<id>` or `https://vk.ru/call/join/<id>` |
| `telemost` | `https://telemost.yandex.ru/j/<id>` or `https://telemost.yandex.com/j/<id>` |

Use a link up to 2,048 bytes long. The `<id>` may contain ASCII letters, digits, hyphens and underscores. This form of `turnRelay` requires exactly five fields.

```yaml
turnRelay:
  provider: vk
  meetingLink: '${TURN_MEETING_LINK}'
  peer: ${TURN_PEER}
  privateKeyContent: ${TURN_CLIENT_PRIVATE_KEY}
  publicKey: ${TURN_SERVER_PUBLIC_KEY}
```

```sh
retriever check -c examples/configs/turn-meeting.yaml
```

Do not combine an invitation with `address`, `ip`, `transport`, `auth` or `caFile`. Keep the link and private key secret.

If a 0.27–0.29 profile contains `credentials`, replace that block with `auth` containing the username and password for your TURN server.

## Retriever updates

`updates.enabled` defaults to `true` and controls background checks. Manual checks remain available when disabled. GitHub Releases is the default source. For another Retriever mirror, `mirror` is its HTTPS root, such as `https://mirror.example.org`. Credentials, queries and fragments are not allowed in the URL. The optional `auth` block supplies credentials for a private mirror.

`transport: auto` uses configured upstreams in declaration order, connecting directly only when none are configured. `upstreams` requires at least one upstream. `via` restricts and orders the selection. Failed routes never fall back to a direct connection unless a `type: direct` entry is selected. `transport: direct` requires no `via`. The example assumes `fi` and `de` already exist.

```yaml
updates:
  enabled: true
  transport: auto
  via: [fi, de]
  mirror: https://mirror.example.org
  auth: {username: reader, password: "${MIRROR_PASSWORD}"}
```

```sh
RETR_UPDATES__ENABLED=true
RETR_UPDATES__TRANSPORT=auto
RETR_UPDATES__VIA='[fi, de]'
RETR_UPDATES__MIRROR=https://mirror.example.org
RETR_UPDATES__AUTH__USERNAME=reader
RETR_UPDATES__AUTH__PASSWORD="${MIRROR_PASSWORD}"
```

The mirror serves the tag at `/nikoano/retriever/releases/latest/download/latest.txt`. Files come from `/nikoano/retriever/releases/download/vX.Y.Z/` for that exact tag. Releases without `latest.txt` cannot be discovered this way. Mirror failure does not trigger a retry against GitHub. Cosign may need Sigstore over the same route. See [installation](install.md).

## DNS

The top-level `dns` section controls name resolution for outbound connections. To accept DNS queries from devices, configure [SmartDNS](smart-dns.md) separately.

| Service | `mode: auto` (default) |
| --- | --- |
| Mirror via `direct` | System DNS |
| Mirror via SSH, SOCKS5, HTTP, HTTPS or VLESS without `allowedIps` | DNS over HTTPS (DoH) through the selected upstream |
| Mirror source with a nonempty `allowedIps` list | System DNS for any upstream |
| General proxy and local TCP forwarding | `direct` uses system DNS. Other upstreams receive and resolve the destination name. |
| SmartDNS | DoH for forwarded DNS queries and SNI proxy destinations |

Mode `doh` forces DoH on all upstreams, including `direct`. Mode `system` uses system DNS and sends the destination IP to the upstream. These settings also apply to hostnames in SOCKS5 UDP. Connecting to the first server by name without a pinned IP requires system DNS in every mode. The first server is the HTTPS proxy for `httpsRelay` and the TURN server for `turnRelay`.

On `SERVFAIL`, Retriever tries the next resolver for that query. `NXDOMAIN` ends the lookup. When querying A and AAAA in parallel, usable addresses from one family are sufficient.

Retriever tries the built-in DoH servers in order, starting with `1.1.1.1`, then `8.8.8.8`, `1.0.0.1` and `8.8.4.4`. The DoH provider sees the queried domain names.

- `servers` replaces the built-in list. Supply at least one server.
- `additional` puts servers ahead of the main list.
- `exclude` removes all endpoints on an IP address or one specific URL before any requests. To exclude both built-in Cloudflare addresses, use `exclude: [1.1.1.1, 1.0.0.1]`.

The address `1.1.1.1` expands to `https://1.1.1.1/dns-query`. For a different path or port, provide an HTTPS URL with a public IP address and a certificate valid for that IP. Credentials, query strings and fragments are not allowed.

```yaml
dns:
  mode: doh
  servers: [1.1.1.1, 8.8.8.8]
```

```sh
retriever check -c examples/configs/socks.yaml --set dns.mode=doh --set 'dns.servers=[1.1.1.1, 8.8.8.8]'
RETR_DNS__MODE=doh RETR_DNS__SERVERS='[1.1.1.1, 8.8.8.8]' retriever check -c examples/configs/socks.yaml
```

Use `RETR_DNS__ADDITIONAL` and `RETR_DNS__EXCLUDE` for additional servers and exclusions. See the [YAML](../../examples/configs/mirror-doh.yaml) and [ENV](../../examples/configs/mirror-doh.env) examples for a mirror via SOCKS5, or the [YAML](../../examples/configs/proxy-dns.yaml) and [ENV](../../examples/configs/proxy-dns.env) examples for proxy resolver lists.

Each DoH attempt takes up to 4 seconds. On a transport failure, Retriever tries the next server and skips the failed server for 30 seconds on that upstream. An `NXDOMAIN` response does not mark a server as unavailable. A and AAAA queries for outbound connections use the selected upstream. Retriever caches destination addresses in memory per upstream for their TTL, up to 300 seconds.

DoH failures do not trigger a system DNS lookup on that upstream. If `direct` is explicitly listed next, the mirror uses system DNS on that route in `auto` mode. Choose `mode: doh` to avoid this.

The mirror defaults to verified public IPs, as does the SNI proxy. Neither resolves the name again before connecting. For HTTPS requests to sources and approved redirects, the mirror uses the hostname from the corresponding URL in TLS and in the `Host` header.

To reach an internal [dedicated source](sources.md), set `allowedIps`, for example `[10.0.0.8/32, 10.0.0.9/32]`. A nonempty list replaces the default set of permitted addresses for this source. **Every** resolved address, including public IPs, must fall within the specified networks. This also applies to token requests and file transfers. Retriever rejects the connection if any address falls outside the list. In `auto` mode, a nonempty list requires system DNS that can resolve the internal names. Explicit `doh` and `system` modes still apply.

## Monitoring

The metrics listener is disabled by default. Set `--metrics-listen 127.0.0.1:9090`, `metrics.listen` or `RETR_METRICS__LISTEN` to enable the [Prometheus endpoint](metrics.md) on a separate port at `/metrics`. Non-loopback addresses require `metrics.auth.username` and `metrics.auth.password`. The `metrics.tls` settings match those of the HTTP proxy. Each listener with automatic TLS needs its own domain.

The [dashboard](dashboard.md) listens on a separate port. Set `dashboard.listen`, `RETR_DASHBOARD__LISTEN` or `--dashboard-listen 127.0.0.1:9091`. The browser page is at `/stats`, with a snapshot at `/stats.json`. The dashboard has its own `auth` and `tls`. Omitting both username and password allows anyone with access to the port to read statistics. With a Hub enabled, a non-loopback dashboard requires `dashboard.auth.password`. A `password` alone accepts any username with the correct password. A `username` alone requires that exact username and an empty password. To protect the data, set a password and configure TLS or restrict access at the network level.

In Telegram, tap **Статистика** (Statistics) for a summary or **Выходы** (Upstreams) to check upstream status. Using the bot or the dashboard does not enable `/metrics` automatically.

### Multi-instance monitoring and management

The `management` section can enable either or both [Hub and Agent](management.md) roles. Both default to off. The Hub dashboard is read-only. If an Agent allows management, an administrator can tap **Экземпляры** (Instances) in the [Hub Telegram bot](telegram.md) and choose the client. Other services continue to run if the Hub becomes unreachable.

- `hub.listen` opens a port for reports and job polling. Outside loopback it requires `hub.tls`. List 1–256 agents in `hub.clients`. Each needs a unique `name` and its own unique `token`.
- `agent.url` is an HTTPS origin without a path, such as `https://hub.example.org:9200`. Set `agent.token` to the corresponding token from `hub.clients`. For a private CA, set `agent.caFile` to its PEM file. Use `agent.via` to order the upstreams. Direct access requires a `type: direct` upstream.
- `agent.interval` and `agent.idleInterval` default to `1m` and `10m`. Use whole seconds between `1s` and `24h`. The idle interval must be at least as long as the regular interval.
- By default, `agent.wakeSsh: true` allows reporting and job polling to open SSH connections. Set it to `false` to save traffic. Background exchanges over SSH will then require a spare channel on an existing connection. The explicit Hub connectivity check for a profile trial may open a new session.
- Set `agent.role` on the client. The default `monitor` allows viewing statistics only. The `diagnostics` role adds Doctor and domain route checks. The `control` role also allows SSH reconnection and listener toggles. The `admin` role additionally allows applying, confirming and rolling back profile trials.
- You can omit `agent.allowControl`. If present, set it to `false` for `monitor` and `true` for other roles. Setting it to `true` without an explicit role fails validation.
- `agent.pollInterval` controls how often the Agent polls the Hub for jobs. It defaults to `15s` and accepts whole seconds from `2s` to `60s`. The `monitor` role never polls for jobs. Separate settings control the reporting frequency.
- For `admin`, `agent.profiles` accepts up to 64 profiles. Each key is a name of 1–32 ASCII letters, digits or `-`, `_`, `.`. The value is a complete nested YAML configuration for the services, excluding `management` and `telegram`. Include the upstreams required by `agent.via` in each profile. The Hub selects profiles by name. Their contents stay on the client.
- `agent.rollbackTimeout` sets the confirmation window after a trial starts. It defaults to `5m`. Use whole seconds from `30s` to `1h` and allow at least three `pollInterval` periods. Without confirmation, the Agent restores the previous configuration locally. Confirmed changes stay in memory until a restart or manual restore.

## Mirror and TLS

```yaml
mirror:
  listen: 0.0.0.0:443
  publicUrl: https://mirror.example.com
  auth:
    password: ${MIRROR_PASSWORD}
  tls:
    mode: auto
    domain: mirror.example.com
    directory: ./acme
upstreams:
  - type: direct
```

- `auto` obtains a Let’s Encrypt certificate through ACME using the TLS-ALPN-01 challenge. Retriever must be reachable from the internet on TCP port 443. If traffic is forwarded to another local port, set `listen` to that port. For a test certificate, set `staging: true` and use a separate directory. Retriever contacts the ACME server directly. Keep ACME state and keys in a protected, persistent directory writable only by the service account.
- `manual` takes the paths to a PEM certificate chain in `cert` and a PEM private key in `key`. Restart Retriever after replacing these files.
- `off` is the default. It applies to a shared mirror with no dedicated sources. If an external server terminates TLS, set `publicUrl` to the external HTTPS URL. Restrict access to the internal port.

Starting with version 0.1.1, `auto` uses ECDSA P-256 keys for newly issued certificates. Renewal begins two-thirds of the way through the certificate’s lifetime. When upgrading from 0.1.0, retain the contents of the ACME directory configured in `tls.directory`. Retriever reads the existing P-384 certificate and ACME account key. After renewal, it uses the new certificate file. The old file, including its private key, remains in the same directory.

The `http` listener accepts the same `tls` section. If both the HTTP proxy and the mirror use `auto`, they need separate domains. Route each domain’s TLS-ALPN-01 challenges to the corresponding listener. A [shared TLS port](#shared-tls-port) requires distinct hostnames even with manual certificates. External TLS termination alone works for a shared mirror without dedicated sources and for an HTTP proxy without a website. Retriever terminates TLS for the website. For VLESS it accepts either TLS or REALITY, depending on the configuration.

Use the canonical origin for `mirror.publicUrl`, including the scheme and no path or trailing slash. A dedicated domain without other applications or cookies is recommended. The shared address is read-only and requires a password by default. The `reader` and `admin` usernames have identical permissions. The mirror supports Basic authentication, Bearer tokens and Cargo tokens.

The `--no-auth` flag disables the mirror password check, including for a mirror defined in `listeners`. For a top-level mirror you can also use `mirror.auth.enabled: false` or `RETR_MIRROR__AUTH__ENABLED=false`. In `listeners`, set `auth: {enabled: false}` on the mirror entry. Restrict network access to the mirror in this mode. The mirror rejects arbitrary CONNECT requests.

### Dedicated sources

Configure [private repositories and publishing](sources.md) under `mirror.sources.<format>.<name>`. Each object specifies an HTTPS base `url` and exactly one of the following fields. Additional endpoints share the main mirror's `via` route.

- `host` sets a fully qualified hostname on the main port. Set `mirror.tls.mode: manual` and supply a certificate covering the mirror and all additional names.
- `port` opens another port on the IP from `mirror.listen`. Clients use the hostname from `mirror.publicUrl`. If all additional endpoints use ports, you can choose `auto` or `manual` TLS.

Dedicated sources require an HTTPS `mirror.publicUrl` and TLS on Retriever itself. The optional `ca` field points to a PEM file of trusted roots for that source's outbound connections. If set, only roots from that file are trusted. Hostname checks stay enabled.

| `auth.mode` | Who checks client access | How Retriever contacts the source |
|---|---|---|
| `anonymous` (default) | Retriever, according to `mirror.auth` | Without upstream credentials |
| `service` | Retriever, mirror password required | With `auth.username` and `auth.password` or an `auth.token` (Bearer) |
| `passthrough` | The upstream repository, with no mirror password check | With the client's credentials, if supplied |

In `service` mode everyone with the mirror password can read with the service account's permissions. In `passthrough` mode configure clients with their own repository credentials. If the source allows anonymous reads, that endpoint allows them too. Publishing requires `passthrough`, `push: true`, a supported format and upstream write permission. It is off by default. HTTP DELETE is blocked.

Responses from dedicated sources and from the authenticated shared mirror include `Cache-Control: private, no-store` and `Vary: Authorization`. Disable any shared HTTP cache in front of the mirror and purge previously cached responses.

### Testing ACME locally

The test requires `openssl`, `curl`, and the [Pebble 2.10.3](https://github.com/letsencrypt/pebble/releases/tag/v2.10.3) executable on `PATH`. Run it from the project root without root privileges.

```sh
cargo test --locked --lib proxy::acme_test::issue_restart_renew -- --ignored --nocapture
```

The test starts a local certificate authority on loopback and completes a TLS-ALPN-01 challenge for `localhost`. After the authority issues a certificate valid for 30 seconds, the test restarts the TLS listener with the same ACME directory, verifies the saved certificate, waits for automatic renewal, and checks the updated file and account key.

The client verifies both the certificate chain and the server name. Only the test trusts the temporary root certificate. To check external DNS and reachability on TCP port 443, run a separate test with a real domain in `staging` mode.

## Disk cache

The example requires the `MIRROR_PASSWORD` environment variable and write access to the current directory.

```sh
retriever run -c examples/configs/mirror-local.yaml --cache --cache-max-size 2GiB --cache-ttl 7d
```

The equivalent settings are `cache.enabled`, `cache.maxSize`, and `cache.ttl`. The default value of `cache.directory` is `./cache`. Each process needs its own directory.

Set a positive size limit, a positive TTL, or both. Specify the size in bytes or use the suffixes KB, MB, GB, KiB, MiB, or GiB. A TTL alone cannot prevent the disk from filling up. Retriever skips responses with `Set-Cookie`, so it may download the same public package more than once if a CDN sets a cookie.

Downloads from the shared mirror address use the same disk cache. Sources with a dedicated `host` or `port` bypass it in every `auth.mode`. The rules below apply to the shared address. The size limit covers data, metadata, and space reserved for downloads in progress. It counts logical file sizes. Leave extra disk space for filesystem overhead and files that are still open. When the cache fills up, Retriever evicts the least recently used entries first. The TTL starts when the write completes. The source’s `Cache-Control` and `Expires` headers can shorten the retention period.

The OCI cache stores objects addressed by digest. Different `Accept` values for the same resource in the same repository share one cache entry. Requests for manifests by tag and for tag lists bypass the cache.

GitHub Releases assets are eligible for caching when requested by a specific tag (`/releases/download/<tag>/`). Requests through `/releases/latest/download/` always go to the source. Files from `mirror.sources.fixed` entries specified as URL strings require an explicit lifetime, either from `cache.ttl` or from the source via `max-age`, `s-maxage`, or `Expires`. The usual cache restrictions apply in all cases, including the exclusion of responses with `Set-Cookie`.

Retriever streams responses of unknown size, partial responses, oversized files, and mutable indexes without saving them to disk. When several clients request the same cache key, a client waits up to 30 seconds for the cache write to finish. It may then download the file independently. Retriever keeps just one cached copy. A failed disk write does not interrupt delivery to the client.

Retriever can rewrite metadata for two requests at a time. Before connecting to a source, it waits up to 10 seconds for a free slot, then returns HTTP 503 if both slots are still busy. The input, decompressed response, and rewritten output each have a separate 64 MiB limit. Parser data structures and network buffers require additional memory.

When streaming an artifact, Retriever waits up to 90 seconds for the next chunk from the source. Time spent waiting for the client to resume reading does not count toward this timeout.

On a cache hit, Retriever checks the internal header and file length. If an entry is missing or corrupt, Retriever releases its space for a new download. It verifies an OCI layer’s SHA-256 when writing the layer to disk and skips rehashing the entire file on each read.

The cache cannot guarantee offline recovery. Clients may still need fresh tags, indexes, or authentication.
