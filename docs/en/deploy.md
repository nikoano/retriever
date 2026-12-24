# Running Retriever in containers

[English](deploy.md) · [Русский](../deploy.md) · [简体中文](../zh-CN/deploy.md)

The `ghcr.io/nikoano/retriever` container runs as UID 65532. This guide covers the mirror, [four SOCKS5 ports over SSH](#multi-ssh) and [SmartDNS](#smartdns). Choose **one** deployment method per service, using either a YAML file or environment variables.

The [YAML and environment variable examples](../../examples/configs/README.en.md) also cover proxies, an SSH server, TCP tunnels, and a mirror with caching enabled.

The Docker and Podman commands set `--stop-timeout 35`. The Compose and Kubernetes examples also allow 35 seconds before forcing the container to stop. This gives Retriever time to finish active transfers within its default [graceful shutdown](configuration.md#graceful-shutdown) timeout of 30 seconds. If the timeout changes, keep the container’s grace period longer than `shutdownTimeout`.

## Docker and Podman

Run the commands from the repository root. Before the image is published, [build it locally](#building-the-image) and replace `ghcr.io/nikoano/retriever:latest` with `retriever:local` in these commands. For long-term deployments, [verify the signature](../../SECURITY.en.md#verifying-a-release) and pin the image digest.

All Docker, Podman, and Compose examples for the mirror use the same environment variables. These Bash commands prompt for a dedicated mirror password and set the mirror URL.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
export MIRROR_URL=http://127.0.0.1:8080
```

The Docker, Podman and Compose examples below publish the shared HTTP listener only on `127.0.0.1:8080` on the host. For remote clients, terminate HTTPS at an external reverse proxy and set `MIRROR_URL` to the external URL without a trailing slash.

For [dedicated sources](sources.md), enable TLS on Retriever itself and mount the certificate and key or the ACME directory. Subdomains configured with `host` use the main port. For each `port`, publish the matching TCP port on the container using the same port number. On Kubernetes, add the corresponding ports to the Service. Make sure `mirror.listen` binds to an address reachable on the container network. The [combined example](../../examples/values.yaml) uses loopback for local use on a host.

### Using a configuration file

[mirror.yaml](../../examples/configs/mirror.yaml) already defines the listening port, a direct outbound connection, the Argo Helm repository, and the Node.js download directory. Retriever reads the mirror URL and password from the environment.

```sh
docker run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
  -e MIRROR_PASSWORD -e MIRROR_URL \
  -v "$PWD/examples/configs/mirror.yaml:/etc/retriever/config.yaml:ro" \
  ghcr.io/nikoano/retriever:latest run -c /etc/retriever/config.yaml
```

```sh
podman run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
  -e MIRROR_PASSWORD -e MIRROR_URL \
  -v "$PWD/examples/configs/mirror.yaml:/etc/retriever/config.yaml:ro" \
  ghcr.io/nikoano/retriever:latest run -c /etc/retriever/config.yaml
```

On hosts with SELinux, the configuration file mount may need `:ro,Z`.

### Using only environment variables

Here Retriever reads all settings from `RETR_*` variables. The examples export the password and pass only the variable name on the command line. This keeps the password out of the process arguments.

```sh
export RETR_MIRROR__AUTH__PASSWORD="$MIRROR_PASSWORD"

docker run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
  -e RETR_MIRROR__AUTH__PASSWORD \
  -e RETR_MIRROR__PUBLIC_URL="$MIRROR_URL" \
  -e RETR_MIRROR__LISTEN=0.0.0.0:8080 \
  -e RETR_UPSTREAMS='[{type: direct}]' \
  -e RETR_MIRROR__SOURCES__HELM__ARGO=https://argoproj.github.io/argo-helm/ \
  -e RETR_MIRROR__SOURCES__FIXED__NODE=https://nodejs.org/dist/ \
  ghcr.io/nikoano/retriever:latest run
```

```sh
export RETR_MIRROR__AUTH__PASSWORD="$MIRROR_PASSWORD"

podman run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
  -e RETR_MIRROR__AUTH__PASSWORD \
  -e RETR_MIRROR__PUBLIC_URL="$MIRROR_URL" \
  -e RETR_MIRROR__LISTEN=0.0.0.0:8080 \
  -e RETR_UPSTREAMS='[{type: direct}]' \
  -e RETR_MIRROR__SOURCES__HELM__ARGO=https://argoproj.github.io/argo-helm/ \
  -e RETR_MIRROR__SOURCES__FIXED__NODE=https://nodejs.org/dist/ \
  ghcr.io/nikoano/retriever:latest run
```

To test the mirror, run this command in a second terminal and enter the password when `curl` prompts for it. The expected response is `{}`.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
```

## Compose

Set the environment variables from the [Docker and Podman section](#docker-and-podman) and choose one of the two commands below.

### Using a YAML configuration file

[compose.yaml](../../examples/compose.yaml) mounts [configs/mirror.yaml](../../examples/configs/mirror.yaml) in the container.

```sh
docker compose -f examples/compose.yaml up -d
```

### Without a separate configuration file

[compose-env.yaml](../../examples/compose-env.yaml) passes all settings through environment variables.

```sh
docker compose -f examples/compose-env.yaml up -d
```

Both options include a health check and support the same `curl` test. The container filesystem is read-only. To use the cache or automatic TLS, mount a separate directory writable by UID 65532.

## Kubernetes

Before deploying, create two Secrets in the target namespace. The `retriever-auth` Secret must contain a `password` key. The `retriever-tls` TLS Secret must contain `tls.crt` and `tls.key`. The manifests pass the password through `secretKeyRef` and mount the certificate and key at `/tls`.

Both manifests create a ConfigMap named `retriever-config`, a Deployment named `retriever`, and a ClusterIP Service named `retriever`. Choose one manifest and replace `mirror.example.com` in its ConfigMap with the mirror’s domain name.

- The [file-based manifest](../../examples/kubernetes-file.yaml) mounts the ConfigMap’s `config.yaml` key at `/etc/retriever/config.yaml`. Set the external URL in `mirror.publicUrl`.
- The [environment-based manifest](../../examples/kubernetes.yaml) uses `envFrom.configMapRef` to pass the ConfigMap’s `RETR_*` fields to the container. Set the external URL in `RETR_MIRROR__PUBLIC_URL`.

Route incoming TCP connections to port 443 on the Service, keeping TLS intact all the way to the Pod. Restart the Pod after changing the settings, certificate, or password.

If the cluster pulls images through a Retriever instance running in that same cluster, avoid a circular dependency at startup. The images needed to start the nodes, the network, Retriever itself, and its dependencies must be available before the mirror starts.

For client configuration, see the guides to [container registries](containers.md) and [package managers](sources.md).

## Multi-SSH

A single Deployment with one replica provides four SOCKS5 ports. Choose one ConfigMap variant, a [YAML file](../../examples/multi/kubernetes-file.yaml) or [environment variables](../../examples/multi/kubernetes.yaml). Both manifests use the same resource names. Until the `0.15.1` image is published, specify an available image from your own build.

Replace the `ssh-*.example.org` hostnames and `relay` username in the ConfigMap. Each listener uses a single upstream specified by `via`. If one server fails, connections to its port will fail without switching to another server. The Deployment uses `Recreate`, so replacing the Pod briefly interrupts all four routes.

| Upstream | SSH host | Pod and Service port | NodePort |
|---|---|---:|---:|
| `de` | `ssh-de.example.org` | 1081 | 30081 |
| `fi` | `ssh-fi.example.org` | 1082 | 30082 |
| `nl` | `ssh-nl.example.org` | 1083 | 30083 |
| `us` | `ssh-us.example.org` | 1084 | 30084 |

Inside the namespace, connect to the `retriever-multi` Service, for instance `retriever-multi:1081`. Outside the cluster, use a node IP and the corresponding [NodePort](https://kubernetes.io/docs/concepts/services-networking/service/#type-nodeport). During migration, release the ports held by the previous Services before reusing those numbers in `nodePort`.

**Restrict access to the node ports to a trusted network.** All four listeners use the username `proxy` and share a password. [SOCKS5 sends the password in cleartext](https://www.rfc-editor.org/rfc/rfc1929.html#section-3) to Retriever. SSH protects the next leg of the connection.

Create two [Secrets](https://kubernetes.io/docs/concepts/configuration/secret/) in the same namespace. The `known_hosts` file must contain verified keys for all four servers. Use an SSH private key without a passphrase. Choose different passwords for the proxy and the dashboard. Each password file should contain a single value without a trailing newline.

```sh
kubectl create secret generic retriever-multi-ssh \
  --from-file=id_ed25519=./id_ed25519 \
  --from-file=known_hosts=./known_hosts
kubectl create secret generic retriever-multi-auth \
  --from-file=socks-password=./socks-password \
  --from-file=dashboard-password=./dashboard-password
```

For one shared [bot](telegram.md), add the `retriever-multi-telegram` Secret before starting the Pod. Set `token` to the bot token, `admins` to a list of numeric IDs such as `[123456789]`, and `via` to a list of upstreams such as `[fi, de]`. The bot stays disabled if this Secret is absent. Restart the Pod after changing a ConfigMap or Secret.

```sh
kubectl apply -f examples/multi/kubernetes-file.yaml
kubectl rollout status deployment/retriever-multi
kubectl port-forward service/retriever-multi-stats 9091:9091
```

The separate `retriever-multi-stats` ClusterIP Service exposes only the dashboard. With port forwarding active, open `http://127.0.0.1:9091/stats` with any username and the password from the `dashboard-password` file. Use `/stats.json` for JSON. Direct HTTP access within the cluster sends the password without encryption. The readiness probe checks the dashboard TCP port. SSH server status becomes available as clients use the proxy.

## SmartDNS

The [SmartDNS](smart-dns.md) examples run one instance with the `openai` and `youtube` profiles. Public TCP port 443 maps to 8443 for DoH, SNI and ACME validation. Public TCP port 853 maps to 8853 for DoT. Plain DNS on port 53 is off. For [TLS-ALPN-01](https://letsencrypt.org/docs/challenge-types/), pass TLS through to Retriever without terminating it on the load balancer.

Replace these three sample values before starting.

| Compose variable | ConfigMap example | Value to use |
|---|---|---|
| `SMART_DNS_DOMAIN` | `dns.example.com` | Public resolver hostname with an A record pointing to the server or load balancer |
| `SMART_DNS_IP` | `203.0.113.10` | Public IP at which clients can reach the SNI proxy on TCP 443 |
| `SMART_DNS_ALLOW` | `198.51.100.0/24` | Client source IP or CIDR network allowed to use DNS and SNI |

DNS and SNI do not require a password. Both `access.allow` lists must permit the client’s address. The Compose variable sets one IP or network for both lists. To permit several addresses, edit the arrays directly. Make sure the load balancer preserves the client IP. Otherwise, the rules apply to the load balancer’s IP. Retriever allows ACME validation through these access rules. The firewall must also allow it on TCP 443.

### SmartDNS with Compose

After replacing the values, run the [file-based manifest](../../examples/smart-dns/compose.yaml) from the repository root. It mounts [config.yaml](../../examples/smart-dns/config.yaml) read-only.

```sh
export SMART_DNS_DOMAIN=dns.example.com
export SMART_DNS_IP=203.0.113.10
export SMART_DNS_ALLOW=198.51.100.0/24
docker compose -f examples/smart-dns/compose.yaml up -d
```

For the [environment-only variant](../../examples/smart-dns/compose-env.yaml), replace `compose.yaml` with `compose-env.yaml` in the last command. The named volume `state` mounts at `/home/nonroot`. Docker initializes a new volume with permissions from the image. For an existing volume, grant write access to UID 65532. Running `docker compose down` keeps the volume. Adding `-v` deletes it.

### SmartDNS on Kubernetes

Choose one manifest, either a [ConfigMap with YAML](../../examples/smart-dns/kubernetes-file.yaml) or a [ConfigMap with environment variables](../../examples/smart-dns/kubernetes.yaml). In the selected file, replace the values in the table, including both occurrences of `198.51.100.0/24`. For the YAML variant, apply the edited manifest with the following command.

```sh
kubectl apply -f examples/smart-dns/kubernetes-file.yaml
```

Use a cluster with TCP `LoadBalancer` support and either a default storage class or an explicit `storageClassName` in the PVC. The Service sets `externalTrafficPolicy: Local` to preserve client IPs. If the external address becomes available only after creating the Service, update DNS and the ConfigMap, reapply the file and restart the `retriever-smart-dns` Deployment. The 1 GiB volume must support `fsGroup: 65532` or already allow this user to write. The `Recreate` strategy prevents two pods from writing to the same volume during updates.

### State and readiness

Both environments use a read-only root filesystem. The working directory `/home/nonroot` is on persistent storage. The `./acme` directory holds certificates and private keys. The examples reserve `./smartdns` for [remote lists and GeoIP](routing.md). These downloads are off by default. When enabled with an empty cache, the sources must be reachable at first startup.

Compose and Kubernetes run `retriever health` to check the local TCP listeners. Certificate issuance can still be in progress when these checks pass. From an allowed client, [verify the certificate and DNS replies separately](smart-dns.md#connect-the-phone).

## Building the image

The Linux amd64 build uses Rust 1.100.1, musl-tools, a C compiler, and CMake.

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --locked --release --target x86_64-unknown-linux-musl
out=$(mktemp -d)
cp LICENSE "$out/"
cp target/x86_64-unknown-linux-musl/release/retriever "$out/retriever-linux-amd64"
docker buildx build --platform linux/amd64 --load -t retriever:local -f .github/release.Dockerfile "$out"
```

For Linux arm64, use `aarch64-unknown-linux-musl` and `arm64` in the commands above. GitHub Actions uses a separate runner for each architecture.

For a release, the `vX.Y.Z` tag must match the package version in `Cargo.toml` prefixed with `v`. The workflow uses the matching section of the Russian `CHANGELOG.md` for the release notes. The [English changelog](../../CHANGELOG.en.md) covers the same versions. It publishes the binaries, installer, checksums, signatures, and license to GitHub Releases and a signed image tagged `X.Y.Z` to GHCR.

Releases run one at a time. The workflow updates `latest` only after it successfully creates the GitHub release and only for the highest stable version. If updating the image tag fails, the published release remains available.

If publication stops partway through, rerun the workflow for the same tag and commit. It resumes uploads to its own draft. For an existing published release it keeps the files and the versioned image tag. If this is the highest stable version, it verifies the image signature and retries the `latest` update. The workflow stops if it finds someone else’s draft or a release without this build’s marker. Check that `latest` points to the signed digest of the highest stable version.

The image size badge in the README uses `image-size.json` from the latest release. It shows the sum of the compressed layer sizes for linux/amd64. When publishing for the first time, check the package visibility on GitHub.
