# SSH with Retriever

[English](ssh.md) · [Русский](../ssh.md) · [简体中文](../zh-CN/ssh.md)

The client can connect to a standard OpenSSH server or to Retriever’s built-in SSH server. A single entry in `upstreams` lets the mirror, both proxies, and local TCP tunnels share one pool of SSH connections. Configure remote port forwarding on the specific SSH upstream that will host the port.

The TUI and Desktop wizards suggest `retr` and port `2222`. The server listens on all IPv4 interfaces at `0.0.0.0:2222` by default. SSH upstreams without a YAML `port` now use `2222`. Set `port: 22` explicitly for an OpenSSH server listening on port 22.

In Automatic mode, the wizard contacts the server when creating the profile and requests its public key without logging in. A matching host and port in `~/.ssh/known_hosts` require a matching key. Otherwise the wizard trusts the first response. **An attacker could impersonate the server on first contact.** For independent verification, supply a trusted key or `known_hosts`. The wizard pins the key in the draft's `serverHostKey`. Once saved, the profile rejects changes until the key is verified and replaced manually. The `check` command works offline.

## Keys

The client can use the local SSH agent (`agent: true`). Without an agent, supply the client's private key as a file path in `privateKey` or as text in `privateKeyContent`. The Retriever server offers the same choice for its private host key (`hostKey` or `hostKeyContent`) and the list of authorized clients (`authorizedKeys` or `authorizedKeysContent`).

Set exactly one of the two fields for each key or list supplied through configuration. Retriever rejects empty values and configurations that set both a path and its corresponding text field. The examples below use files. For a service set up with the [Linux installation guide](install.md), the `retriever` user must be able to read them. To supply keys without separate files, see [Keys in YAML and environment variables](#keys-in-yaml-and-environment-variables).

```sh
sudo install -d -o retriever -g retriever -m 700 /var/lib/retriever/config/ssh
sudo -u retriever ssh-keygen -q -t ed25519 -N '' -f /var/lib/retriever/config/ssh/id_ed25519
```

The SSH client accepts an encrypted private key with `privateKeyPassphrase`. Use `privateKeyPassphrase: '${SSH_KEY_PASSPHRASE}'` for an environment variable. Keep the passphrase and key out of repositories and images. A Retriever SSH server still needs an unencrypted host key.

To use the local agent, set `agent: true` and omit `privateKey`, `privateKeyContent` and `privateKeyPassphrase`. Retriever contacts the agent via `SSH_AUTH_SOCK` on Unix or the local OpenSSH agent on Windows. The `check` command does not contact the agent. Use `doctor` or a real connection to test it. A trusted host key is still required.

## Option 1. An existing OpenSSH server

Set the username in the client configuration to an existing SSH account and add the public key to that account’s `authorized_keys` on the server. Both `sshd_config` and the options on the key must allow TCP forwarding in the required direction. Proxies and local tunnels need local forwarding. The `reverse` section needs remote forwarding. The `PermitOpen` and `PermitListen` restrictions also apply. See [sshd_config](https://man.openbsd.org/sshd_config) for details.

Use a dedicated forwarding account without interactive shell access. When setting permissions and network restrictions, remember that TCP forwarding lets the key holder connect to hosts the server can reach.

## Option 2. Retriever’s SSH server

On the server, create a directory with the same permissions as on the client. Generate a separate host key pair.

```sh
sudo install -d -o retriever -g retriever -m 700 /var/lib/retriever/config/ssh
sudo -u retriever ssh-keygen -q -t ed25519 -N '' -f /var/lib/retriever/config/ssh/host_ed25519
```

List one OpenSSH public key per line for trusted clients. Retriever does not support options before the key. For a file-based setup, store the list in `authorized_keys`. The example below sets up a new server with a single verified client key, `id_ed25519.pub`. When updating the list, include every key that should retain access. The `install` command replaces the entire file.

```sh
sudo install -d -o root -g retriever -m 750 /etc/retriever/ssh
sudo install -o root -g retriever -m 640 id_ed25519.pub /etc/retriever/ssh/authorized_keys
```

```yaml
server:
  listen: "0.0.0.0:2222"
  username: relay
  hostKey: /var/lib/retriever/config/ssh/host_ed25519
  authorizedKeys: /etc/retriever/ssh/authorized_keys
  allowReverse: false
  gatewayPorts: false
```

The username `relay` is local to Retriever. It requires no corresponding Linux account. The server accepts only public key authentication and allows TCP forwarding. Shell access, command execution, and SFTP are unavailable. Restart the service after changing keys.

## Verifying the host key

Obtain the server’s public host key in advance through a trusted channel, such as the VPS console. For Retriever, use `host_ed25519.pub` from the previous section. For OpenSSH, run `sshd -T` on the server to find the configured host key paths and obtain the corresponding `.pub` files.

Each SSH upstream accepts at most one of the following sources for verifying the server’s identity.

- `knownHosts` specifies the path to a `known_hosts` file.
- `knownHostsContent` takes text in the same format, including the host address at the start of each entry.
- `serverHostKey` pins **one** verified public key to this upstream, for example `ssh-ed25519 AAAA... [comment]`. Supply a line from the `.pub` file without a hostname or port. The comment is optional. A `SHA256:…` fingerprint is insufficient.

If all three fields are absent, Retriever reads `~/.ssh/known_hosts` for the account running the process. The installed service runs as `retriever`. Configuration validation fails if the file is missing or has no entry for the required host and port. The client rejects connections when the presented key differs from the trusted key. An empty field is an error and does not trigger the default lookup. Starting Retriever with a YAML file does not write new keys to it.

The following example assumes the verified public key is already on the client as `verified-host.pub`. These commands create a dedicated `known_hosts` file for a fresh installation. As with `authorized_keys` on the Retriever server, the service account must have no write access to this file or any of its parent directories. Write access to the directory would let the service replace even a file owned by `root`.

```sh
printf '[ssh.example.org]:2222 ' > known_hosts
cat verified-host.pub >> known_hosts
sudo install -d -o root -g retriever -m 750 /etc/retriever/ssh
sudo install -o root -g retriever -m 640 known_hosts /etc/retriever/ssh/known_hosts
```

For port 22, use just the hostname or IP address in the first field, without brackets or a port number, for example `ssh.example.org`. The hostname or IP address must match `host`. Put each key on its own line.

The client rejects the entire `known_hosts` list if any entry has an OpenSSH marker such as `@revoked` or `@cert-authority`, even for an unrelated host. This rule applies to `knownHosts`, `knownHostsContent`, and the default file. If the shared file contains markers, give Retriever a dedicated list of verified, currently valid keys. Removing only the `@revoked` marker would cause the client to trust a revoked key.

For keys obtained with `ssh-keyscan`, calculate each fingerprint with `ssh-keygen -lf` and compare it with a fingerprint from an independent, trusted source **before** adding the key. The client rejects unknown or changed host keys. Host certificates are unsupported.

## Client configuration

In this example, both proxies are available only on the local machine. The local tunnel forwards port 15432 on the client to port 5432 on the SSH server itself. Omit any unused sections.

```yaml
socks:
  listen: "127.0.0.1:1080"
http:
  listen: "127.0.0.1:3128"
tunnels:
  - listen: "127.0.0.1:15432"
    target: "127.0.0.1:5432"
upstreams:
  - type: ssh
    host: ssh.example.org
    port: 2222
    username: relay
    privateKey: /var/lib/retriever/config/ssh/id_ed25519
    knownHosts: /etc/retriever/ssh/known_hosts
```

These commands validate the configuration and run the client in the foreground. If the client already runs as a service, validate the configuration and use `sudo retr restart` in place of `run`.

```sh
sudo -u retriever retriever check --config /etc/retriever/config.yaml
sudo -u retriever retriever run --config /etc/retriever/config.yaml
```

To test both proxies, run these commands from another terminal.

```sh
curl -I --proxy socks5h://127.0.0.1:1080 https://example.org/
curl -I --proxy http://127.0.0.1:3128 https://example.org/
```

## Keys in YAML and environment variables

Fields ending in `Content` accept the original text with line breaks intact. No additional Base64 encoding is required. Retriever parses the text in memory without writing temporary key files. Use a YAML literal block (`|`) for a multiline value. A `${NAME}` substitution keeps the key itself out of the YAML file.

On the client, `SSH_CLIENT_KEY` contains the client’s private key. `SSH_SERVER_HOST_KEY` holds the server’s verified public key from the `.pub` file.

```yaml
socks:
  listen: "127.0.0.1:1080"
upstreams:
  - type: ssh
    host: ssh.example.org
    port: 2222
    username: relay
    privateKeyContent: "${SSH_CLIENT_KEY}"
    knownHostsContent: |
      [ssh.example.org]:2222 ${SSH_SERVER_HOST_KEY}
```

On the Retriever server, `SSH_HOST_KEY_CONTENT` contains the private host key. `SSH_AUTHORIZED_KEYS_CONTENT` lists the clients’ public keys, one per line.

```yaml
server:
  listen: "0.0.0.0:2222"
  username: relay
  hostKeyContent: "${SSH_HOST_KEY_CONTENT}"
  authorizedKeysContent: |
    ${SSH_AUTHORIZED_KEYS_CONTENT}
```

The following commands validate the client and server configurations separately without a YAML file. Each assumes the corresponding `SSH_*` variables are already in the process environment. The client pins the server’s key with `serverHostKey`. Single quotes around the value of `RETR_UPSTREAMS` keep the shell from expanding `${NAME}`. Retriever parses the array before substituting the key text.

```sh
RETR_SOCKS__LISTEN=127.0.0.1:1080 RETR_UPSTREAMS='[{type: ssh, host: ssh.example.org, port: 2222, username: relay, privateKeyContent: "${SSH_CLIENT_KEY}", serverHostKey: "${SSH_SERVER_HOST_KEY}"}]' retriever check
```

On the server, double quotes preserve the line breaks in the environment variable values.

```sh
RETR_SERVER__LISTEN=0.0.0.0:2222 RETR_SERVER__USERNAME=relay RETR_SERVER__HOST_KEY_CONTENT="$SSH_HOST_KEY_CONTENT" RETR_SERVER__AUTHORIZED_KEYS_CONTENT="$SSH_AUTHORIZED_KEYS_CONTENT" retriever check
```

In Kubernetes, use `env[].valueFrom.secretKeyRef` to populate the key variables. Keep private keys out of ConfigMaps, Git, container images, and command-line arguments, including `--set`. Restrict access to secrets and the process environment. Restart the process or Pod after changing keys.

The [configuration examples](../../examples/configs/README.en.md) include matching YAML and `.env` files for a client with a pinned host key (`ssh-server-host-key`), a client with a known hosts list (`ssh-known-hosts-content`) and a server with inline keys (`server-content`).

## Remote port forwarding

Place `reverse` alongside `knownHosts` in the SSH upstream configuration.

```yaml
reverse:
  - listen: "127.0.0.1:18080"
    target: "127.0.0.1:8080"
```

Connections to port 18080 on the SSH server go to port 8080 on the client. Set `listen` to an IP address and a port. Each `listen` port must be nonzero and unique within the upstream. For `target`, use a hostname or IP address and a port from 1 to 65535, such as `local.example:80` or `[::1]:8080`. The `check` command rejects addresses containing a scheme or credentials.

On a Retriever server, remote port forwarding requires `allowReverse: true`. By default, this allows only loopback addresses. To expose a port on an external interface, also set `gatewayPorts: true` and specify the interface’s IP address or `0.0.0.0` in `listen`. Anyone who can reach that port can then access the forwarded service. OpenSSH applies its own `GatewayPorts` rules.

With `reverse` enabled, Retriever keeps at least one connection to this server open, even when `minConnections: 0`. The remote port belongs to that specific SSH server and cannot fail over to another upstream. After a disconnect, Retriever reconnects and registers the remote ports again. Clients must reopen any interrupted streams.

[`retriever health`](configuration.md#commands) works even without local listeners. It checks that every SSH server configured with `reverse` has accepted all requested forwards and that the corresponding sessions remain open. Once the client detects a disconnect, the check fails until it registers the ports again. In mixed mode, it also checks the local listeners.

Run the check with the same configuration, Linux user and network namespace as `retriever run`. The client reports its status over an abstract Unix socket without creating a file on disk. The check opens no new SSH connections and sends no traffic to `target`. Check the destination service separately.

## Connection pool

To customize the pool, add an optional `pool` section alongside `knownHosts`. The default values are shown below.

```yaml
pool:
  minConnections: 0
  maxConnections: 16
  targetChannelsPerConnection: 8
  maxChannelsPerConnection: 128
  maxConcurrentHandshakes: 2
  maxQueue: 256
  idleTimeout: 5m
  timeout: 15s
```

- Each TCP stream uses one channel. A single SSH connection can carry several channels at once.
- As demand grows, the pool aims for one connection per `targetChannelsPerConnection` channels. With the default settings, the target for 100 channels is 13 connections. This count includes connections still being established.
- The pool picks the least busy connection. `maxConnections` limits the number of connections and `maxChannelsPerConnection` limits the channels on each one. Up to `maxConcurrentHandshakes` connections can authenticate concurrently.
- `maxQueue` limits the number of pending requests for channels. Once the queue fills, this upstream immediately returns an error for new requests. `timeout` limits the total time spent waiting for and opening a channel. The same value also limits how long an SSH connection can take to establish.
- The pool closes unused connections above `minConnections` after a continuous idle period of `idleTimeout`. A channel with an open TCP stream stays active even while no data flows. With a minimum of zero and no remote forwards, the first request after the pool empties waits for a new connection and authentication.
- SSH keepalives run every 30 seconds to detect disconnects on idle connections. After a connection failure, retries use a delay of 1 to 32 seconds. Retries continue only while there is demand or the pool needs to maintain its minimum.

### Choosing a connection under load

For connections with the same number of channels, the pool prefers lower latency. It compares the higher of two measurements in milliseconds — successful channel opening time and RTT to the SSH server. Ties favor the connection with less throughput in the previous interval and fewer bytes since the start of the current interval. Both directions and remote forwards count. Bytes are measured before encryption and after decryption.

- RTT is measured with an SSH keepalive and its reply. The extra probe runs at most once every 15 seconds, only on connections with open channels and traffic in the latest sampling interval. It never opens a new connection. Channel opening time and RTT are smoothed separately, with each new measurement given 25% weight. Both metrics start at zero until measured.
- If the smoothed RTT on a busy connection exceeds twice its best observed RTT by more than 5 ms, queued requests can trigger one extra connection within `maxConnections`. Existing streams stay on their original connection.
- When connections have reached their target load and another session is authenticating, a request can wait up to twice the measured latency, including time already spent in the queue. The threshold is clamped to 25–100 ms and capped at a quarter of `timeout`. After that, a request can take a spare channel above the target, subject to `maxChannelsPerConnection`.
- The first unexpected disconnect allows immediate recovery. Another disconnect within a minute adds a one-second pause. Further disconnects double it up to 32 seconds. Connections lost in the same dispatch cycle count as one incident. Normal `idleTimeout` closures do not count.

### Testing pool settings

The [pool test](../../tests/ssh_pool.py) has the [same isolation requirements](../../tests/load.en.md#isolation) as the load generator. It runs the SSH client, SSH server, HTTP proxy and mirror in one process. One client opens the first channel. Then 32 clients open HTTP CONNECT tunnels and hold them until the last tunnel opens. Each transfer checks the local mirror’s response to `GET /v2/`. The burst repeats after a pause.

```sh
cargo build --release --locked
for target in 4 8 16; do
  python3 tests/ssh_pool.py --target "$target"
done
python3 tests/ssh_pool.py --pause 60
python3 tests/ssh_pool.py --idle 2
```

The table shows medians across three runs on Linux amd64 over loopback with a one-second pause. Burst latency is the time to the slowest CONNECT confirmation. Peak RSS covers the whole process. The comparison uses 0.1.4 and a local build with adaptive connection selection.

| Build | Target | Sessions on repeat | First channel, ms | 32 channels, ms | Repeat, ms | Peak RSS, MiB |
|---|---:|---:|---:|---:|---:|---:|
| 0.1.4 | 4 | 8 | 1.59 | 20.40 | 5.82 | 11.53 |
| 0.1.4 | 8 | 4 | 1.48 | 19.07 | 5.84 | 11.15 |
| 0.1.4 | 16 | 2 | 1.59 | 16.06 | 5.66 | 10.92 |
| Adaptive | 4 | 8 | 1.64 | 20.11 | 5.81 | 11.84 |
| Adaptive | 8 | 4 | 1.53 | 20.25 | 5.99 | 11.41 |
| Adaptive | 16 | 2 | 1.83 | 19.49 | 5.56 | 11.00 |

In a separate run with default settings, all four sessions remained available after a 60-second pause. With `idleTimeout: 2s`, they served another burst a second later and closed within four seconds of inactivity. The defaults remain a zero minimum, a five-minute idle timeout and a target of eight channels. These settings reuse connections across short bursts and distribute 32 channels over four sessions. A target of 16 had shorter waits in this test, but losing one of two sessions would interrupt more streams. A short loopback test does not measure the effect of adaptation on a congested remote network.

A separate 0.3.0 release run with defaults opened its first channel in 1.55 ms. The last of 32 parallel channels opened in 15.67 ms. After 60 seconds all four sessions remained available, and the next burst took 7.99 ms. With `--idle 2` the pool reached zero after four seconds without requests.

### SSH library version

In `russh` 0.67.1, closing a channel locally left its state in memory until the SSH connection ended. Reusing connections requires the library to handle the peer’s `CHANNEL_CLOSE` reply correctly. For this reason, Cargo pins revision `f176bac20df1784bd44affed9a9d2d268a4dea88` from [PR 887](https://github.com/Eugeny/russh/pull/887). Cargo downloads the dependency from GitHub on the first build. The binary requires no access to GitHub at runtime.

When switching to a published version of the library, run `locally_closed_channels_finish_on_one_connection` and repeat the load test with long-lived SSH connections.
