# 在容器中运行 Retriever

[English](../en/deploy.md) · [Русский](../deploy.md) · [简体中文](deploy.md)

`ghcr.io/nikoano/retriever` 容器以 UID 65532 运行。本指南介绍镜像服务、[通过 SSH 连接的四个 SOCKS5 端口](#multi-ssh) 和 [SmartDNS](#smartdns) 的部署方式。每项服务只需选择**一种**配置方式，使用 YAML 文件或环境变量。

[YAML 和环境变量示例](../../examples/configs/README.zh-CN.md)还涵盖代理、SSH 服务器、TCP 隧道和启用缓存的镜像服务。

Docker 和 Podman 命令设置了 `--stop-timeout 35`。Compose 和 Kubernetes 示例也会在强制停止容器前等待 35 秒。这样，Retriever 就有时间在默认的 30 秒[优雅关闭](configuration.md#优雅关闭)期限内完成正在进行的传输。修改超时设置时，请确保容器的终止宽限期长于 `shutdownTimeout`。

## Docker 和 Podman

请在仓库根目录执行命令。如果镜像尚未发布，请先[在本地构建镜像](#构建镜像)，再将命令中的 `ghcr.io/nikoano/retriever:latest` 替换为 `retriever:local`。对于长期运行的部署，建议先[验证签名](../../SECURITY.zh-CN.md#验证发布版本)，再使用镜像摘要锁定版本。

Docker、Podman 和 Compose 的镜像服务示例均使用相同的环境变量。以下 Bash 命令会提示输入镜像服务的专用密码，并设置服务地址。

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
export MIRROR_URL=http://127.0.0.1:8080
```

下方 Docker、Podman 和 Compose 示例仅在宿主机的 `127.0.0.1:8080` 上公开共享镜像的 HTTP 端口。若要支持远程客户端，请在外部反向代理上启用 HTTPS，并将 `MIRROR_URL` 设为不含末尾斜杠的外部地址。

使用[独立源](sources.md)时，请在 Retriever 本身启用 TLS，并挂载证书和密钥或 ACME 目录。使用 `host` 的子域名共用主端口。每个 `port` 都需要映射容器上同一端口号的 TCP 端口。在 Kubernetes 中，请将相应的端口加入 Service。确保 `mirror.listen` 绑定的地址可从容器网络访问。[综合示例](../../examples/values.yaml)使用适合在宿主机本地运行的回环地址。

### 使用配置文件

[mirror.yaml](../../examples/configs/mirror.yaml) 已定义监听端口、直连出口、Argo Helm 仓库和 Node.js 下载目录。Retriever 从环境变量中读取镜像服务的 URL 和密码。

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

如果主机启用了 SELinux，挂载配置文件时可能需要使用 `:ro,Z`。

### 仅使用环境变量

在以下示例中，Retriever 从 `RETR_*` 环境变量读取所有配置。示例先将密码导出为环境变量，随后在命令行上仅传递变量名，以免密码出现在进程参数中。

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

要测试镜像服务，请在另一个终端运行以下命令，并在 `curl` 提示时输入密码。预期响应为 `{}`。

```sh
curl -fu reader http://127.0.0.1:8080/v2/
```

## Compose

按照 [Docker 和 Podman](#docker-和-podman) 一节中的说明设置环境变量，然后选择以下两条命令之一。

### 使用 YAML 配置文件

[compose.yaml](../../examples/compose.yaml) 将 [configs/mirror.yaml](../../examples/configs/mirror.yaml) 挂载到容器内。

```sh
docker compose -f examples/compose.yaml up -d
```

### 无需单独的配置文件

[compose-env.yaml](../../examples/compose-env.yaml) 通过环境变量传递所有设置。

```sh
docker compose -f examples/compose-env.yaml up -d
```

两种方式都包含健康检查，并支持使用上面的 `curl` 命令进行测试。容器文件系统为只读。如需启用缓存或自动 TLS，请另行挂载一个 UID 65532 可写的目录。

## Kubernetes

部署前，请在目标命名空间中创建两个 Secret。`retriever-auth` 必须包含 `password` 键，TLS 类型的 `retriever-tls` 必须包含 `tls.crt` 和 `tls.key`。部署清单通过 `secretKeyRef` 传递密码，并将证书和密钥挂载到 `/tls`。

两份清单都会创建名为 `retriever-config` 的 ConfigMap、名为 `retriever` 的 Deployment 和名为 `retriever` 的 ClusterIP Service。请选择其中一份，并将其 ConfigMap 中的 `mirror.example.com` 替换为镜像服务的域名。

- [使用配置文件的清单](../../examples/kubernetes-file.yaml)将 ConfigMap 的 `config.yaml` 键挂载到 `/etc/retriever/config.yaml`。请在 `mirror.publicUrl` 中设置对外提供的 URL。
- [使用环境变量的清单](../../examples/kubernetes.yaml)通过 `envFrom.configMapRef` 将 ConfigMap 中的 `RETR_*` 字段传递给容器。请在 `RETR_MIRROR__PUBLIC_URL` 中设置对外提供的 URL。

将入站 TCP 连接转发至 Service 的 443 端口，让 TLS 连接一直透传到 Pod。更改配置、证书或密码后，请重启 Pod。

如果集群通过部署在同一集群内的 Retriever 实例拉取镜像，请避免在启动时产生循环依赖。在镜像服务启动前，集群必须能获取启动节点、网络、Retriever 本身及其依赖项所需的镜像。

客户端配置请参阅[容器镜像仓库](containers.md)和[包管理器](sources.md)指南。

## Multi-SSH

一个 Deployment 运行一个副本，提供四个 SOCKS5 端口。请选择一份清单，使用 ConfigMap 中的 [YAML 文件](../../examples/multi/kubernetes-file.yaml)或[环境变量](../../examples/multi/kubernetes.yaml)。两份清单的资源名称相同。在 `0.15.1` 镜像发布之前，请指定可用的自行构建的镜像。

请将 ConfigMap 中的 `ssh-*.example.org` 和用户名 `relay` 替换为实际值。每个入口的 `via` 仅指定一个出口。如果其中一台服务器不可用，对应端口的连接会失败，不会切换至其他服务器。Deployment 使用 `Recreate` 策略，更换 Pod 时，四条路由都会短暂中断。

| 出口 | SSH 服务器 | Pod 与 Service 端口 | NodePort |
|---|---|---:|---:|
| `de` | `ssh-de.example.org` | 1081 | 30081 |
| `fi` | `ssh-fi.example.org` | 1082 | 30082 |
| `nl` | `ssh-nl.example.org` | 1083 | 30083 |
| `us` | `ssh-us.example.org` | 1084 | 30084 |

在同一命名空间内，客户端可以通过 Service 名称连接，例如 `retriever-multi:1081`。在集群外，请使用节点 IP 和对应的 [NodePort](https://kubernetes.io/docs/concepts/services-networking/service/#type-nodeport)。迁移时，可以先释放旧 Service 占用的端口，再将 `nodePort` 改为原来的端口号。

**请将节点端口的访问范围限制在可信网络内。** 四个入口使用相同的用户名 `proxy` 和密码。客户端通过 [SOCKS5 明文传输密码](https://www.rfc-editor.org/rfc/rfc1929.html#section-3)给 Retriever。SSH 保护从 Retriever 到 SSH 服务器的连接。

请在同一命名空间中创建两个 [Secret](https://kubernetes.io/docs/concepts/configuration/secret/)。`known_hosts` 文件应包含四台服务器已核实的公钥。SSH 私钥不应设置口令。代理和面板应使用不同的密码。每个密码文件只包含一个值，结尾不能有换行符。

```sh
kubectl create secret generic retriever-multi-ssh \
  --from-file=id_ed25519=./id_ed25519 \
  --from-file=known_hosts=./known_hosts
kubectl create secret generic retriever-multi-auth \
  --from-file=socks-password=./socks-password \
  --from-file=dashboard-password=./dashboard-password
```

如需共用一个[机器人](telegram.md)，请在启动 Pod 之前添加 `retriever-multi-telegram` Secret。将 `token` 设为机器人令牌，将 `admins` 设为数字 ID 列表（如 `[123456789]`），将 `via` 设为出口列表（如 `[fi, de]`）。未创建此 Secret 时，机器人保持关闭。更改 ConfigMap 或 Secret 后，请重启 Pod。

```sh
kubectl apply -f examples/multi/kubernetes-file.yaml
kubectl rollout status deployment/retriever-multi
kubectl port-forward service/retriever-multi-stats 9091:9091
```

独立的 `retriever-multi-stats` ClusterIP Service 只提供面板。启用端口转发后，打开 `http://127.0.0.1:9091/stats`，输入任意用户名和 `dashboard-password` 文件中的密码。使用 `/stats.json` 获取 JSON 数据。在集群内直接通过 HTTP 访问时，密码以明文传输。就绪探针检查面板的 TCP 端口。客户端使用代理后，面板开始显示 SSH 服务器状态。

## SmartDNS

[SmartDNS](smart-dns.md) 示例部署单个实例并启用 `openai` 和 `youtube` 预设列表。外部 TCP 443 映射到容器的 8443 端口，用于 DoH、SNI 和 ACME 验证。外部 TCP 853 映射到 8853 端口，用于 DoT。默认不开启 53 端口上的明文 DNS。[TLS-ALPN-01](https://letsencrypt.org/docs/challenge-types/) 验证要求将 TLS 连接直接转发到 Retriever，负载均衡器不能终止 TLS。

启动前请替换以下三个示例值。

| Compose 变量 | ConfigMap 示例 | 应填入的值 |
|---|---|---|
| `SMART_DNS_DOMAIN` | `dns.example.com` | 解析器的公网域名，A 记录指向服务器或负载均衡器的公网地址 |
| `SMART_DNS_IP` | `203.0.113.10` | 客户端可通过 TCP 443 访问 SNI 代理的公网 IP |
| `SMART_DNS_ALLOW` | `198.51.100.0/24` | 允许使用 DNS 和 SNI 的客户端源 IP 或 CIDR 网段 |

DNS 和 SNI 无需密码。两处 `access.allow` 都必须允许客户端地址。Compose 中的同一变量为两个列表指定一个 IP 或网段。要允许多个地址，可直接编辑配置中的数组。负载均衡器应保留客户端 IP，否则访问规则将作用于负载均衡器的 IP。Retriever 的访问规则允许 ACME 验证通过。防火墙也必须允许验证连接到达 TCP 443。

### 使用 Compose 部署 SmartDNS

替换示例值后，在仓库根目录运行[使用 YAML 的清单](../../examples/smart-dns/compose.yaml)。该清单以只读方式挂载 [config.yaml](../../examples/smart-dns/config.yaml)。

```sh
export SMART_DNS_DOMAIN=dns.example.com
export SMART_DNS_IP=203.0.113.10
export SMART_DNS_ALLOW=198.51.100.0/24
docker compose -f examples/smart-dns/compose.yaml up -d
```

若选择[仅使用环境变量的清单](../../examples/smart-dns/compose-env.yaml)，请将最后一条命令中的 `compose.yaml` 替换为 `compose-env.yaml`。命名卷 `state` 挂载在 `/home/nonroot`。Docker 会使用镜像中的权限初始化新卷。使用已有卷时，请确保 UID 65532 可写。`docker compose down` 默认保留卷，添加 `-v` 会删除该卷。

### 在 Kubernetes 中部署 SmartDNS

请选择一份清单，可以使用[包含 YAML 的 ConfigMap](../../examples/smart-dns/kubernetes-file.yaml)，也可以使用[包含环境变量的 ConfigMap](../../examples/smart-dns/kubernetes.yaml)。请在所选文件中替换表格中的示例值，包括两处 `198.51.100.0/24`。修改使用 YAML 的清单后，可执行以下命令。

```sh
kubectl apply -f examples/smart-dns/kubernetes-file.yaml
```

集群需支持 TCP `LoadBalancer` 服务，并提供默认存储类或在 PVC 中明确指定 `storageClassName`。Service 通过 `externalTrafficPolicy: Local` 保留客户端 IP。如果创建 Service 之后才能获得外部地址，请更新 DNS 和 ConfigMap，重新应用清单并重启 `retriever-smart-dns` Deployment。容量为 1 GiB 的持久卷必须支持 `fsGroup: 65532` 或已为该用户授予写权限。`Recreate` 策略可避免更新期间两个 Pod 同时写入同一个卷。

### 持久化与就绪检查

两种环境中的根文件系统均为只读。工作目录 `/home/nonroot` 位于持久卷上。`./acme` 保存证书和私钥。示例已为[远程列表与 GeoIP](routing.md) 设置了 `./smartdns` 目录，默认关闭相关下载。启用这些功能后，如果首次启动时缓存为空，必须能连接到相应的数据源。

Compose 和 Kubernetes 通过 `retriever health` 检查本地 TCP 监听端口。检查通过时，证书可能仍在签发中。请使用获准的客户端[单独验证证书和 DNS 应答](smart-dns.md#连接手机)。

## 构建镜像

构建 Linux amd64 版本需要 Rust 1.100.1、musl-tools、C 编译器和 CMake。

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --locked --release --target x86_64-unknown-linux-musl
out=$(mktemp -d)
cp LICENSE "$out/"
cp target/x86_64-unknown-linux-musl/release/retriever "$out/retriever-linux-amd64"
docker buildx build --platform linux/amd64 --load -t retriever:local -f .github/release.Dockerfile "$out"
```

构建 Linux arm64 版本时，请将上述命令中的编译目标和架构分别改为 `aarch64-unknown-linux-musl` 和 `arm64`。GitHub Actions 为每种架构使用独立的运行器。

发布版本时，请在 `Cargo.toml` 中的包版本号前加上 `v`，并将结果用作标签 `vX.Y.Z`。工作流从俄语版 `CHANGELOG.md` 的对应章节提取发行说明。[中文更新日志](../../CHANGELOG.zh-CN.md)也收录了相同的版本。工作流将二进制文件、安装脚本、校验和、签名和许可证发布到 GitHub Releases，并将带有 `X.Y.Z` 标签的已签名镜像发布到 GHCR。

发布工作流每次只处理一个版本。只有在 GitHub 上成功发布版本，且该版本是最高的稳定版本时，工作流才会更新 `latest`。若更新镜像标签失败，已发布的版本仍然可用。

若发布中断，可以针对同一标签和同一提交重新运行工作流。工作流会继续向自己创建的发布草稿上传文件。对于已发布的版本，工作流会保留现有文件和镜像的版本标签。如果该版本是最高的稳定版本，工作流会验证镜像签名并再次尝试设置 `latest`。遇到其他工作流或用户创建的草稿，或缺少本次构建标记的发行版时，工作流会停止。请确认 `latest` 指向最高稳定版本已签名的镜像摘要。

README 中的镜像大小徽章使用最新发布版本的 `image-size.json`，显示 linux/amd64 镜像各层压缩后的大小总和。首次发布时，请在 GitHub 上检查包的可见性。
