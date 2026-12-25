# Configuring Retriever

[English](configuration.md) · [Русский](../configuration.md) · [简体中文](../zh-CN/configuration.md)

The [configuration examples](../../examples/configs/README.en.md) include a complete YAML file and a list of environment variables for each scenario. Run the commands in this guide from the repository root.

## Commands

```sh
retriever generate-config
retriever check --config examples/configs/socks.yaml
retriever run --config examples/configs/socks.yaml
retriever health --config examples/configs/socks.yaml
retriever doctor --config examples/configs/socks.yaml --url https://repo.maven.apache.org/maven2/
```

- `generate-config` prints a minimal YAML configuration for a local SOCKS5 proxy.
- `check` validates the configuration, key files, certificates, and SSH host key entry. It makes no network connections.
- `run` starts all configured services in a single process. Send SIGTERM or press Ctrl+C to [shut it down gracefully](#graceful-shutdown).
- `health` checks local TCP ports. For local tunnels it looks for a listening socket in `/proc/self/net/tcp` or `/proc/self/net/tcp6` in the process’s network namespace. This requires access to procfs. The check neither opens a tunnel to the destination nor tests connectivity to the remote server. Use `doctor` to check upstreams without local listeners.
- `doctor` loads the configuration, establishes a TLS connection through each upstream, and sends an HTTP HEAD request. The default URL is `https://registry-1.docker.io/v2/`. Docker Hub’s 401 response means the server is reachable and requires authentication. A 5xx response counts as an error. To test another registry, supply its HTTPS URL without any secrets.

After a host installation, you can use `retr` in place of `retriever` if the installer could create the symlink. See the [installation guide](install.md).

## Settings

Specify the YAML file with `-c`, `--config`, or the `RETR_CONFIG` environment variable. All settings can also come from the environment. Omitting a service’s configuration section disables that service. Outbound connections require an explicit `upstreams` list.

```sh
RETR_SOCKS__LISTEN=127.0.0.1:1080 \
RETR_UPSTREAMS='[{type: direct}]' \
retriever run
```

In environment variable names, a double underscore separates fields and a single underscore separates words in a camelCase field name. For example, `RETR_MIRROR__PUBLIC_URL` maps to `mirror.publicUrl`. YAML strings support `${NAME}` substitutions. Use variables without the `RETR_` prefix for substitutions. Retriever reports an error if a referenced variable is missing.

Retriever first processes the YAML file and its substitutions. It then applies `RETR_*` environment variables, followed by `--set path=value` and explicit CLI flags. An override replaces an entire array. Other processes may be able to read command-line arguments, so use protected files or environment secrets for passwords.

Inside `RETR_UPSTREAMS`, Retriever expands `${NAME}` in the SSH fields `privateKeyContent`, `knownHostsContent` and `serverHostKey` after parsing the list. Inside `RETR_SERVER` it does so for `hostKeyContent` and `authorizedKeysContent`. Direct values of `RETR_SERVER__HOST_KEY_CONTENT` and `RETR_SERVER__AUTHORIZED_KEYS_CONTENT` are read as plain text with line breaks. See [SSH keys](ssh.md#keys-in-yaml-and-environment-variables).

### Graceful shutdown

On SIGTERM or Ctrl+C, Retriever stops accepting new connections, closes idle HTTP keep-alive connections, and gives active transfers time to finish, including transfers over SSH channels. By default, Retriever waits up to 30 seconds before closing any remaining connections. A second SIGTERM or Ctrl+C ends the wait immediately.

Set the timeout with the top-level YAML field `shutdownTimeout`, the `RETR_SHUTDOWN_TIMEOUT` environment variable, or the `--shutdown-timeout` option on `run`, `check`, `health`, and `doctor`. Use `30s` for the default timeout or `0s` for immediate shutdown. A service manager or container runtime must allow more time than this before forcibly stopping the process.

## Listeners and upstreams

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

`listen` specifies an IP address and a port. SOCKS5 and HTTP listeners bound to non-loopback addresses require a username and password. SOCKS5 supports TCP CONNECT and optional [UDP ASSOCIATE](udp.md). The `socks.udp` setting defaults to false. The HTTP proxy accepts requests with an absolute HTTP URL and supports CONNECT tunnels.

A client of either proxy can connect to any address the selected upstream can reach. Limit access to trusted clients. Restrict access to plain SOCKS5 and unencrypted HTTP at the network level. Anyone who can reach the listening port of a local TCP tunnel can connect to its fixed destination.

Retriever tries upstreams in the order listed. The `socks5`, `http`, and `https` types take an `address` and an optional `auth` section. With `https`, TLS protects the connection to the HTTP proxy. See the [SSH guide](ssh.md) for `ssh`. Use `type: direct` to allow direct connections.

If a connection fails, Retriever tries the next upstream. If the TCP connection to an HTTP or SOCKS5 proxy itself fails, Retriever skips that upstream for five seconds when there is another option. Failure to connect to a specific destination leaves the order unchanged for other requests. The SSH pool manages its own reconnections.

Retriever retries on a new request. Repository responses such as 401 and 404 do not trigger failover. Existing streams stay on their original upstream. The client must retry interrupted downloads.

## Monitoring

The metrics listener is disabled by default. Set `--metrics-listen 127.0.0.1:9091`, `metrics.listen` or `RETR_METRICS__LISTEN` to enable the [Prometheus endpoint](metrics.md) on a separate port at `/metrics`. Non-loopback addresses require `metrics.auth.username` and `metrics.auth.password`. The `metrics.tls` settings match those of the HTTP proxy. Each listener with automatic TLS needs its own domain.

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
- `off` is the default. If an external server terminates TLS, set `publicUrl` to the external HTTPS URL. Restrict access to the internal port.

Starting with version 0.1.1, `auto` uses ECDSA P-256 keys for newly issued certificates. Renewal begins two-thirds of the way through the certificate’s lifetime. When upgrading from 0.1.0, retain the contents of the ACME directory configured in `tls.directory`. Retriever reads the existing P-384 certificate and ACME account key. After renewal, it uses the new certificate file. The old file, including its private key, remains in the same directory.

The `http` listener accepts the same `tls` section. If both the HTTP proxy and the mirror use `auto`, they need separate domains. Route each domain’s TLS-ALPN-01 challenges to the corresponding listener. To share a domain, terminate TLS externally or configure certificates manually.

Use the mirror’s canonical public URL without a path or trailing slash. A dedicated domain without other applications or cookies is recommended. The mirror requires a password by default. The `reader` and `admin` usernames have the same read-only access. The mirror supports Basic authentication, Bearer tokens, and Cargo tokens. All mirror users can access every configured source, so keep private repositories out of the mirror.

Retriever does not forward the mirror password to external sources. With authentication enabled, responses to clients include `Cache-Control: private, no-store` and `Vary: Authorization`. Disable any shared HTTP cache in front of the mirror and purge previously cached responses. Retriever’s built-in cache continues to work.

Only the mirror supports the anonymous read option. To enable it, use `mirror.auth.enabled: false`, `RETR_MIRROR__AUTH__ENABLED=false`, or `--no-auth`. Restrict network access to the mirror in this mode. The mirror rejects arbitrary CONNECT requests and write operations.

The mirror uses HTTPS to contact sources and follow allowed redirects. It resolves each hostname through local DNS, checks that the IP address is public, and connects to the verified address while preserving the original Host header and TLS server name. The mirror needs working local DNS even when using SOCKS5 or SSH. For general proxy traffic, the remote endpoint can resolve the destination name.

### Testing ACME locally

The test requires `openssl`, `curl`, and the [Pebble 2.10.3](https://github.com/letsencrypt/pebble/releases/tag/v2.10.3) executable on `PATH`. Run it from the project root without root privileges.

```sh
cargo test --locked --bin retriever proxy::acme_test::issue_restart_renew -- --ignored --nocapture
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

All sources in an instance share the cache. The size limit covers data, metadata, and space reserved for downloads in progress. It counts logical file sizes. Leave extra disk space for filesystem overhead and files that are still open. When the cache fills up, Retriever evicts the least recently used entries first. The TTL starts when the write completes. The source’s `Cache-Control` and `Expires` headers can shorten the retention period.

Retriever streams responses of unknown size, partial responses, oversized files, and mutable indexes without saving them to disk. For OCI, the cache stores individual objects by digest. When several clients request the same cache key, a client waits up to 30 seconds for the cache write to finish. It may then download the file independently. Retriever keeps just one cached copy. A failed disk write does not interrupt delivery to the client.

Retriever can rewrite metadata for two requests at a time. Before connecting to a source, it waits up to 10 seconds for a free slot, then returns HTTP 503 if both slots are still busy. The input, decompressed response, and rewritten output each have a separate 64 MiB limit. Parser data structures and network buffers require additional memory.

When streaming an artifact, Retriever waits up to 90 seconds for the next chunk from the source. Time spent waiting for the client to resume reading does not count toward this timeout.

On a cache hit, Retriever checks the internal header and file length. If an entry is missing or corrupt, Retriever releases its space for a new download. It verifies an OCI layer’s SHA-256 when writing the layer to disk and skips rehashing the entire file on each read.

The cache cannot guarantee offline recovery. Clients may still need fresh tags, indexes, or authentication.
