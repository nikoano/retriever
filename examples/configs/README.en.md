# Retriever configuration examples

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

Each example comes in two equivalent formats, a complete YAML file and a list of environment variables in a `.env` file. Choose either format. A single Retriever process can run multiple listeners.

[Proxies](#proxies) · [SSH and tunnels](#ssh-and-tcp-tunnels) · [Mirror](#mirror) · [Cache](#mirror-cache) · [Environment variables](#environment-variables)

## Quick start

Run the commands from the repository root. Both examples start a local SOCKS5 proxy on `127.0.0.1:1080`. Make sure port 1080 is free and clear any leftover `RETR_CONFIG` or other `RETR_*` variables from previous runs.

**Using a configuration file**

```sh
retriever check -c examples/configs/socks.yaml
retriever run -c examples/configs/socks.yaml
```

**Using environment variables**

```sh
(
  set -ea
  . ./examples/configs/socks.env
  retriever check
  retriever run
)
```

Retriever does not read `.env` files automatically. The `.` command executes the file in the shell, so review it first. The `-a` option exports the variables, and the parentheses keep them local to this run.

Test the connection from a second terminal.

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

To try another example, replace `socks` in the file name with the name of the configuration and set the variables listed in the tables below before starting Retriever. For example, the [local mirror](mirror-local.yaml) requires only a password. The following Bash commands prompt for it.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
retriever check -c examples/configs/mirror-local.yaml
retriever run -c examples/configs/mirror-local.yaml
```

Test the mirror from a second terminal with `curl -fu reader http://127.0.0.1:8080/v2/`. Enter the same password when prompted.

In Compose, use the service’s `env_file` field to load the `.env` file. The `docker run --env-file` option handles quoting and substitution differently. See the [Docker and Podman commands](../../docs/en/deploy.md) and the [deployment manifests in the parent directory](../).

## Proxies

Unless otherwise specified, SOCKS5 and HTTP listen on loopback ports 1080 and 3128, respectively. In names containing `via`, the last component identifies the upstream. The `proxy-tls` and `proxy-acme` examples encrypt the connection from the client to Retriever.

| Scenario | Configuration | Environment variables |
|---|---|---|
| Local SOCKS5 on port 1080 with direct outbound connections | [socks.yaml](socks.yaml) · [.env](socks.env) | — |
| Local SOCKS5 on port 1080 with [UDP ASSOCIATE](../../docs/en/udp.md) and direct outbound connections | [socks-udp.yaml](socks-udp.yaml) · [.env](socks-udp.env) | — |
| Local HTTP proxy with CONNECT on port 3128 | [http.yaml](http.yaml) · [.env](http.env) | — |
| SOCKS5 and HTTP on loopback with username `proxy` and a password | [proxy-auth.yaml](proxy-auth.yaml) · [.env](proxy-auth.env) | `PROXY_PASSWORD` |
| HTTPS proxy listening on port 8443 with username `proxy` and a certificate from a PEM file | [proxy-tls.yaml](proxy-tls.yaml) · [.env](proxy-tls.env) | `PROXY_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| HTTPS proxy on port 443 with username `proxy` and automatic certificate issuance | [proxy-acme.yaml](proxy-acme.yaml) · [.env](proxy-acme.env) | `PROXY_PASSWORD`, `PROXY_DOMAIN` |
| HTTP on port 3128 through an authenticated SOCKS5 upstream on port 1081 | [proxy-via-socks5.yaml](proxy-via-socks5.yaml) · [.env](proxy-via-socks5.env) | `UPSTREAM_PASSWORD` |
| SOCKS5 on port 1080 through HTTP CONNECT on port 3129 | [proxy-via-http.yaml](proxy-via-http.yaml) · [.env](proxy-via-http.env) | — |
| SOCKS5 on port 1080 through an authenticated HTTPS proxy | [proxy-via-https.yaml](proxy-via-https.yaml) · [.env](proxy-via-https.env) | `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| Two local listeners with a primary SOCKS5 upstream and an HTTP proxy as fallback | [proxy-failover.yaml](proxy-failover.yaml) · [.env](proxy-failover.env) | — |

## SSH and TCP tunnels

Use `server` and `client` to connect two Retriever instances. Use `ssh-openssh` or `mirror-via-ssh` with an existing OpenSSH server. The [SSH guide](../../docs/en/ssh.md) covers key generation and fingerprint verification.

| Scenario | Configuration | Environment variables |
|---|---|---|
| Retriever SSH server on port 2222 for user `relay` with reverse forwarding disabled | [server.yaml](server.yaml) · [.env](server.env) | [SSH server](#environment-variables) |
| SSH server on port 2222 for `relay` with keys from the environment | [server-content.yaml](server-content.yaml) · [.env](server-content.env) | `SSH_HOST_KEY_CONTENT`, `SSH_AUTHORIZED_KEYS_CONTENT` |
| SSH server that allows reverse forwarding only on loopback | [server-reverse.yaml](server-reverse.yaml) · [.env](server-reverse.env) | [SSH server](#environment-variables) |
| SSH server that allows clients to open a remote port on an external interface | [server-gateway.yaml](server-gateway.yaml) · [.env](server-gateway.env) | [SSH server](#environment-variables) |
| SOCKS5 and HTTP through a standard OpenSSH server on port 22 | [ssh-openssh.yaml](ssh-openssh.yaml) · [.env](ssh-openssh.env) | [SSH client](#environment-variables) |
| SOCKS5 over SSH on port 2222 with a pinned server public key | [ssh-server-host-key.yaml](ssh-server-host-key.yaml) · [.env](ssh-server-host-key.env) | `SSH_HOST`, `SSH_USER`, `SSH_CLIENT_KEY`, `SSH_SERVER_HOST_KEY` |
| SOCKS5 over SSH on port 2222 with `known_hosts` from the environment | [ssh-known-hosts-content.yaml](ssh-known-hosts-content.yaml) · [.env](ssh-known-hosts-content.env) | `SSH_HOST`, `SSH_USER`, `SSH_CLIENT_KEY`, `SSH_KNOWN_HOSTS_CONTENT` |
| SOCKS5 through a Retriever pool of 1 to 8 SSH connections | [ssh-pool.yaml](ssh-pool.yaml) · [.env](ssh-pool.env) | [SSH client](#environment-variables) |
| Direct TCP forwarding from port 15432 to `db.example.org:5432`. Replace the example destination | [tunnel.yaml](tunnel.yaml) · [.env](tunnel.env) | — |
| Two TCP tunnels over SSH to ports 5432 and 6379 on the server | [ssh-tunnel.yaml](ssh-tunnel.yaml) · [.env](ssh-tunnel.env) | [SSH client](#environment-variables) |
| Reverse forwarding from 127.0.0.1:18080 on the server to 127.0.0.1:8080 on the client | [ssh-reverse.yaml](ssh-reverse.yaml) · [.env](ssh-reverse.env) | [SSH client](#environment-variables) |
| Reverse forwarding on a specific server address and port | [ssh-gateway.yaml](ssh-gateway.yaml) · [.env](ssh-gateway.env) | [SSH client](#environment-variables), `REVERSE_LISTEN` |
| SOCKS5, HTTP, and a mirror sharing a Retriever SSH pool. The pool can close all connections when idle | [client.yaml](client.yaml) · [.env](client.env) | [SSH client](#environment-variables), `MIRROR_PASSWORD` |

### SSH keys from the environment

These three examples take key contents as text with actual line breaks. Use OpenSSH private keys without a passphrase. Prefer injecting these values from a secret manager. The container environment and the output of `docker compose config` may contain keys.

- On the client, `SSH_CLIENT_KEY` holds the client’s private key. To connect to `server-content`, set `SSH_HOST` to the hostname without a port and use `SSH_USER=relay`.
- For `ssh-server-host-key`, set `SSH_SERVER_HOST_KEY` to a single verified server public key line (`ssh-ed25519 AAAA…`) without a hostname. This option requires no `known_hosts` file.
- For `ssh-known-hosts-content`, set `SSH_KNOWN_HOSTS_CONTENT` to the contents of a verified `known_hosts` file with an entry such as `[ssh.example.org]:2222`. The hostname must match `SSH_HOST`.
- On the server, `SSH_HOST_KEY_CONTENT` holds the server’s private key. Set `SSH_AUTHORIZED_KEYS_CONTENT` to the authorized client public keys, one per line. Keep each private key on its own side of the connection.

In the client `.env` files, a backslash before `$` defers key substitution until Retriever starts. For example, `\${SSH_CLIENT_KEY}` reaches `RETR_UPSTREAMS` as `${SSH_CLIENT_KEY}`. Retriever substitutes the key after parsing the list. In sh and Bash, export the key variables before starting Retriever.

In Compose, `env_file` alone does not pass through the host variables that Retriever needs to resolve these placeholders. List both key variables by name under `environment`. This service fragment assumes the Compose file is in the repository root.

```yaml
env_file:
  - ./examples/configs/ssh-server-host-key.env
environment:
  - SSH_CLIENT_KEY
  - SSH_SERVER_HOST_KEY
```

For `ssh-known-hosts-content.env`, replace `SSH_SERVER_HOST_KEY` with `SSH_KNOWN_HOSTS_CONTENT`. In `server-content.env`, the shell or Compose assigns the values directly to `RETR_SERVER__HOST_KEY_CONTENT` and `RETR_SERVER__AUTHORIZED_KEYS_CONTENT`. Omit the source variables from `environment`. If they were exported in the shell, run `unset SSH_HOST_KEY_CONTENT SSH_AUTHORIZED_KEYS_CONTENT` in the subshell after sourcing `server-content.env` and before starting Retriever.

## Mirror

All mirror configurations support the built-in sources. Docker, Maven, npm, PyPI, and other clients use different [endpoints on the same mirror](../../docs/en/sources.md). Unless otherwise specified, the mirror listens on `127.0.0.1:8080`. Use the username `reader` with explicit paths.

| Scenario | Configuration | Environment variables |
|---|---|---|
| Local mirror on port 8080 with password authentication and direct outbound connections | [mirror-local.yaml](mirror-local.yaml) · [.env](mirror-local.env) | `MIRROR_PASSWORD` |
| Local mirror on port 8080 and Prometheus metrics on port 9090 with separate passwords | [metrics.yaml](metrics.yaml) · [.env](metrics.env) | `MIRROR_PASSWORD`, `METRICS_PASSWORD` |
| Mirror in a container or behind a reverse proxy with the Argo Helm repository and Node.js downloads | [mirror.yaml](mirror.yaml) · [.env](mirror.env) | `MIRROR_URL`, `MIRROR_PASSWORD` |
| Local mirror without authentication, bound only to 127.0.0.1 | [mirror-no-auth.yaml](mirror-no-auth.yaml) · [.env](mirror-no-auth.env) | — |
| HTTPS mirror on port 8443 with a certificate and key loaded from files | [mirror-tls.yaml](mirror-tls.yaml) · [.env](mirror-tls.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| Mirror on port 443 with automatic certificate issuance | [mirror-acme.yaml](mirror-acme.yaml) · [.env](mirror-acme.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD` |
| Mirror through SOCKS5 on port 1081 | [mirror-via-socks5.yaml](mirror-via-socks5.yaml) · [.env](mirror-via-socks5.env) | `MIRROR_PASSWORD` |
| Mirror through HTTP CONNECT on port 3129 | [mirror-via-http.yaml](mirror-via-http.yaml) · [.env](mirror-via-http.env) | `MIRROR_PASSWORD` |
| Mirror through an authenticated HTTPS proxy | [mirror-via-https.yaml](mirror-via-https.yaml) · [.env](mirror-via-https.env) | `MIRROR_PASSWORD`, `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| Mirror through OpenSSH on port 22 without a local proxy | [mirror-via-ssh.yaml](mirror-via-ssh.yaml) · [.env](mirror-via-ssh.env) | [SSH client](#environment-variables), `MIRROR_PASSWORD` |
| Primary SSH upstream on port 2222 with SOCKS5 on port 1081 as fallback | [mirror-failover.yaml](mirror-failover.yaml) · [.env](mirror-failover.env) | [SSH client](#environment-variables), `MIRROR_PASSWORD` |

## Mirror cache

In each example, the local mirror stores files in `./cache`. Without a `cache` section, Retriever streams files without storing them. A TTL alone leaves the cache size unlimited, so allow enough free disk space.

| Scenario | Configuration | Environment variables |
|---|---|---|
| LRU eviction at 2 GiB | [mirror-cache-lru.yaml](mirror-cache-lru.yaml) · [.env](mirror-cache-lru.env) | `MIRROR_PASSWORD` |
| Retention for up to one day with no size limit | [mirror-cache-ttl.yaml](mirror-cache-ttl.yaml) · [.env](mirror-cache-ttl.env) | `MIRROR_PASSWORD` |
| Total limit of 2 GiB and retention for up to 7 days | [mirror-cache.yaml](mirror-cache.yaml) · [.env](mirror-cache.env) | `MIRROR_PASSWORD` |

## Environment variables

- **SSH client with key files.** Set `SSH_HOST` to the hostname without a port, `SSH_USER` to the username, `SSH_KEY` to the path to a private key without a passphrase, and `SSH_KNOWN_HOSTS` to the path to a verified known_hosts file. The Retriever server examples require `SSH_USER=relay` and a `[host]:2222` entry in known_hosts. The OpenSSH examples use port 22.
- **SSH server with key files.** Set `SSH_HOST_KEY` to the path to the server’s private key and `SSH_AUTHORIZED_KEYS` to the file listing authorized client public keys. The server listens on `0.0.0.0:2222` in all examples.
- **Reverse tunnel.** Pair `ssh-reverse` on the client with `server-reverse` on the server. To expose a port beyond loopback, use `ssh-gateway` and `server-gateway`. Set `REVERSE_LISTEN` to the IP address and port on the server. With `0.0.0.0:18080`, anyone who can reach that server port can access the client’s local service.
- **Proxy.** The `PROXY_PASSWORD` variable protects access to Retriever. For an authenticated upstream proxy, the examples use the username `upstream` and the password in `UPSTREAM_PASSWORD`. For an HTTPS proxy, set `UPSTREAM_ADDRESS` to an address without a scheme, such as `proxy.example.org:443`. Examples that use `127.0.0.1:1081` and `127.0.0.1:3129` assume proxies are already listening on those ports.
- **Mirror.** Set `MIRROR_PASSWORD` to a dedicated password. The `mirror` configuration requires a `MIRROR_URL` with a scheme and no trailing slash. This configuration accepts HTTP requests on `0.0.0.0:8080`. Restrict access to the port on the host or put the mirror behind an HTTPS reverse proxy. Use `mirror-local` for access from the same machine.
- **Metrics.** The `metrics` example uses the username `prometheus` and a dedicated password in `METRICS_PASSWORD`. Run `curl -fu prometheus http://127.0.0.1:9090/metrics` to check the endpoint. Authentication is mandatory outside loopback.
- **TLS.** Set `TLS_CERT` and `TLS_KEY` to the paths to the PEM files. Set `MIRROR_DOMAIN` and `PROXY_DOMAIN` to domain names without a scheme or port. For ACME, the server must accept external connections on TCP port 443 and the Retriever process must have write access to `./acme`. To test certificate issuance, use `staging: true` and a separate directory. See [TLS settings](../../docs/en/configuration.md#mirror-and-tls) for details.

Set the complete `upstreams` and `tunnels` lists in `RETR_UPSTREAMS` and `RETR_TUNNELS`, respectively. In `.env` files, the shell or Compose expands variables inside the lists, except for [SSH keys from the environment](#ssh-keys-from-the-environment). For other values containing a single quote or newline, use the YAML file for the same example. Retriever expands variables after parsing the YAML. Keep real passwords and keys out of the repository.
