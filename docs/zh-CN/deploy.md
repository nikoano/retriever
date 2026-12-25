# 在容器中运行 Retriever

[English](../en/deploy.md) · [Русский](../deploy.md) · [简体中文](deploy.md)

`ghcr.io/nikoano/retriever` 容器以 UID 65532 运行。每个环境只需选择**一种**部署方式。每组示例配置的镜像服务相同，分别使用 YAML 文件和环境变量。

[YAML 和环境变量示例](../../examples/configs/README.zh-CN.md)还涵盖代理、SSH 服务器、TCP 隧道和启用缓存的镜像服务。

Docker 和 Podman 命令设置了 `--stop-timeout 35`。Compose 和 Kubernetes 示例也会在强制停止容器前等待 35 秒。这样，Retriever 就有时间在默认的 30 秒[优雅关闭](configuration.md#优雅关闭)期限内完成正在进行的传输。修改超时设置时，请确保容器的终止宽限期长于 `shutdownTimeout`。

## Docker 和 Podman

请在仓库根目录执行命令。如果镜像尚未发布，请先[在本地构建镜像](#构建镜像)，再将命令中的 `ghcr.io/nikoano/retriever:latest` 替换为 `retriever:local`。对于长期运行的部署，建议先[验证签名](../../SECURITY.zh-CN.md#验证发布版本)，再使用镜像摘要锁定版本。

Docker、Podman 和 Compose 的所有示例都使用相同的环境变量。以下 Bash 命令会提示输入镜像服务的专用密码，并设置服务地址。

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
export MIRROR_URL=http://127.0.0.1:8080
```

所有示例都只在 `127.0.0.1:8080` 上提供 HTTP 服务。若要支持远程客户端，请在外部反向代理上终止 HTTPS 连接，并将 `MIRROR_URL` 设置为对外提供的 URL，末尾不加斜杠。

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
