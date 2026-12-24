# SSH with Retriever

[Русский](../ssh.md) · [English](ssh.md)

The client can connect to a standard OpenSSH server or to Retriever’s built-in SSH server. A single entry in `upstreams` lets the mirror, both proxies, and local TCP tunnels share one pool of SSH connections. Configure remote port forwarding on the specific SSH upstream that will host the port.

## Keys

The client needs a dedicated key pair. Supply its private key as a file path in `privateKey` or as text in `privateKeyContent`. The Retriever server offers the same choice for its private host key (`hostKey` or `hostKeyContent`) and the list of authorized clients (`authorizedKeys` or `authorizedKeysContent`).

Each pair requires exactly one field. Retriever rejects empty values and configurations that set both a path and its corresponding text field. The examples below use files. For a service set up with the [Linux installation guide](install.md), the `retriever` user must be able to read them. To supply keys without separate files, see [Keys in YAML and environment variables](#keys-in-yaml-and-environment-variables).

```sh
sudo install -d -o retriever -g retriever -m 700 /var/lib/retriever/config/ssh
sudo -u retriever ssh-keygen -q -t ed25519 -N '' -f /var/lib/retriever/config/ssh/id_ed25519
```

Retriever currently supports only keys without a passphrase. Keep the private key on the client and out of repositories and container images. Transfer only `id_ed25519.pub` to the server.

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

If all three fields are absent, Retriever reads `~/.ssh/known_hosts` for the account running the process. The installed service runs as `retriever`. Configuration validation fails if the file is missing or has no entry for the required host and port. The client rejects connections when the presented key differs from the trusted key. An empty field is an error and does not trigger the default lookup. Retriever never learns keys on first use.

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

Connections to port 18080 on the SSH server go to port 8080 on the client. Each `listen` address consists of an IP address and a port. Port numbers must be nonzero and unique within the upstream.

On a Retriever server, remote port forwarding requires `allowReverse: true`. By default, this allows only loopback addresses. To expose a port on an external interface, also set `gatewayPorts: true` and specify the interface’s IP address or `0.0.0.0` in `listen`. Anyone who can reach that port can then access the forwarded service. OpenSSH applies its own `GatewayPorts` rules.

With `reverse` enabled, Retriever keeps at least one connection to this server open, even when `minConnections: 0`. The remote port belongs to that specific SSH server and cannot fail over to another upstream. After a disconnect, Retriever reconnects and registers the remote ports again. Clients must reopen any interrupted streams.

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

### SSH library version

In `russh` 0.67.1, closing a channel locally left its state in memory until the SSH connection ended. Reusing connections requires the library to handle the peer’s `CHANNEL_CLOSE` reply correctly. For this reason, Cargo pins revision `f176bac20df1784bd44affed9a9d2d268a4dea88` from [PR 887](https://github.com/Eugeny/russh/pull/887). Cargo downloads the dependency from GitHub on the first build. The binary requires no access to GitHub at runtime.

When switching to a published version of the library, run `locally_closed_channels_finish_on_one_connection` and repeat the load test with long-lived SSH connections.
