# 通过 Retriever 拉取容器镜像

[English](../en/containers.md) · [Русский](../containers.md) · [简体中文](containers.md)

请将示例中的 `mirror.example.com` 替换为 Retriever 实例的域名。该实例需要使用客户端信任的 HTTPS 证书。示例使用用户名 `reader` 和镜像服务的专用密码，从 Docker Hub、Quay、GHCR 和 registry.k8s.io 拉取公开镜像。

## 使用自己的账号登录和发布

在[独立源示例](sources.md)中，`hub.mirror.example.com` 指向 Docker Hub，`mirror.example.com:5443` 指向私有仓库。请使用对应上游的凭据分别登录。镜像路径中无需再添加上游域名。Docker Hub 官方镜像需带 `library/`。请使用[具备相应仓库权限的 Docker Hub 令牌](https://docs.docker.com/security/access-tokens/)。发布会修改上游仓库。以下示例需要本地已有 `my-image:1.0` 镜像。

```sh
docker login hub.mirror.example.com --username "$DOCKER_USER"
docker pull hub.mirror.example.com/library/alpine:3.22
docker tag my-image:1.0 hub.mirror.example.com/"$DOCKER_USER"/my-image:1.0
docker push hub.mirror.example.com/"$DOCKER_USER"/my-image:1.0

docker login mirror.example.com:5443
docker tag my-image:1.0 mirror.example.com:5443/team/my-image:1.0
docker push mirror.example.com:5443/team/my-image:1.0
```

使用 Helm OCI 时，执行 `helm registry login mirror.example.com:5443`，并将 `oci://mirror.example.com:5443/team` 作为 `helm push` 的目标。Kubernetes 中的 `imagePullSecret` 应绑定到含端口的独立地址。下方使用 `ns` 的 `containerd` 配置和共享路径仅用于共享镜像。

支持 Basic 和 [Bearer](https://docs.docker.com/reference/api/registry/auth/)。使用 Bearer 透传时，未授权的 `/v2/` 请求必须返回 401 和 `WWW-Authenticate`。Retriever 将客户端引导至本地 `/.retriever/oci/token`。上游令牌地址必须与 `tokenUrl` 或默认值完全一致。Docker Hub 使用 `https://auth.docker.io/token`，GHCR 使用 `https://ghcr.io/token`，Quay 使用 `https://quay.io/v2/auth`，其他仓库默认使用同一来源的 `/auth`。请仅指定可信且不含查询参数的地址。

申请令牌时，Retriever 要求响应中只有一个 `WWW-Authenticate` 头，且各参数名唯一。如果响应中有多个认证质询或重复参数名，即使仅大小写不同，Retriever 也会拒绝该响应。

继续上传的 URL 必须与仓库同源。暂不支持跨域上传到外部存储。镜像层可以分块上传，禁止通过 DELETE 取消。中断后，未完成的上传可能仍保留在上游。请在测试仓库中推送并按摘要拉取镜像，验证实际服务器的兼容性。

## 选择上游镜像仓库

- 如果将 Retriever 配置为 containerd 的镜像加速器，containerd 会在请求的 `ns` 查询参数中传递原始仓库地址。这样，部署清单中的 `quay.io/argoproj/argocd:v3.1.7` 等镜像名可以保持不变。
- 如果直接把 Retriever 当作镜像仓库使用，主机名后的第一段路径表示上游仓库。例如，`mirror.example.com/quay.io/argoproj/argocd:v3.1.7` 指向 Quay。
- 如果请求中没有 `ns`，也没有可识别的仓库前缀，Retriever 会使用 Docker Hub。为避免歧义，建议明确写出仓库名，例如 `mirror.example.com/docker.io/library/alpine:3.22`。

客户端会自动在主机名后加上 `/v2/`。登录成功说明客户端有权访问 Retriever。要验证能否下载镜像，还需要实际拉取一次。

共享 OCI 镜像支持对标签列表（`tags/list`）分页。独立源还支持对引用制品列表（`referrers`）分页。如果上游返回的 `rel="next"` 链接有效、路径相同且 `last` 值有变化，Retriever 会返回 `Link` 响应头。该链接保留客户端的原始路径、`ns` 参数和 `referrers` 的 `artifactType` 筛选条件。

## Docker Engine

```sh
docker login mirror.example.com --username reader
docker pull mirror.example.com/docker.io/library/alpine:3.22
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
docker pull mirror.example.com/ghcr.io/stakater/reloader:v1.4.25
docker pull mirror.example.com/registry.k8s.io/pause:3.10
```

Docker Engine 内置的 [`registry-mirrors` 配置](https://docs.docker.com/docker-hub/image-library/mirror/)仅适用于 Docker Hub。镜像名中包含 Retriever 主机名时，客户端会选用 Retriever 的凭据。即使已执行 `docker login mirror.example.com`，当 Docker 在后台将发往 `docker.io` 的请求转到 Retriever 时，客户端也未必会发送这组凭据。

## 在 Kubernetes 中明确指定镜像地址

如果镜像名以 Retriever 的主机名开头，在应用所在的命名空间中配置标准的 [imagePullSecret](https://kubernetes.io/docs/concepts/containers/images/#specifying-imagepullsecrets-on-a-pod) 即可。其中必须包含 `mirror.example.com` 对应的凭据。以下 PodSpec 片段引用名为 `retriever-login`、类型为 `kubernetes.io/dockerconfigjson` 的 Secret。

```yaml
imagePullSecrets:
  - name: retriever-login
containers:
  - name: app
    image: mirror.example.com/docker.io/library/alpine:3.22
```

明确指定 Retriever 地址后，无需在节点上配置镜像加速器。若要保留原始镜像名，则需要在所有能运行 Pod 的节点上配置容器运行时，包括允许调度 Pod 的服务端节点。

## k3s

将镜像配置合并到现有的 `/etc/rancher/k3s/registries.yaml`。在节点上将 `REPLACE_ME` 替换为密码，将文件权限设为 `0600`，并确保该文件不会提交到 Git。

```yaml
mirrors:
  docker.io:
    endpoint: ["https://mirror.example.com"]
  quay.io:
    endpoint: ["https://mirror.example.com"]
  ghcr.io:
    endpoint: ["https://mirror.example.com"]
  registry.k8s.io:
    endpoint: ["https://mirror.example.com"]
configs:
  "mirror.example.com":
    auth:
      username: reader
      password: "REPLACE_ME"
```

配置将在下次按计划重启 `k3s` 或 `k3s-agent` 后生效。各版本的差异见 [k3s 文档](https://docs.k3s.io/installation/private-registry)。默认情况下，如果镜像加速器不可用，k3s 可能回退到原始仓库。在支持的版本中，可以使用 `--disable-default-registry-endpoint` 禁止对已明确配置的仓库执行此回退。

可在节点上运行以下命令测试镜像拉取。

```sh
sudo k3s crictl pull quay.io/argoproj/argocd:v3.1.7
```

## 使用 containerd 的 Kubernetes

当前启用的 CRI 插件通过 `config_path` 指定仓库配置目录。如果还没有设置该参数，请参考对应版本的示例，将其添加到 `/etc/containerd/config.toml`。如果相应的 TOML 配置节已存在，在该节内补充此参数即可，保留其余设置。

containerd 2.x 使用版本 3 的配置文件时，添加以下配置。

```toml
[plugins."io.containerd.cri.v1.images".registry]
  config_path = "/etc/containerd/certs.d"
```

containerd 1.x 使用版本 2 的配置文件时，添加以下配置。

```toml
[plugins."io.containerd.grpc.v1.cri".registry]
  config_path = "/etc/containerd/certs.d"
```

修改主配置文件后需要重启 containerd。更改 `hosts.toml` 无需重启即可生效。详情见 [containerd 仓库配置指南](https://github.com/containerd/containerd/blob/main/docs/hosts.md)。

## 使用内置 containerd 的 k0s

在 k0s 1.36 及以上版本中，如果使用默认的托管配置，可在 `/etc/k0s/containerd.d/cri-registry.toml` 中指定仓库配置目录。

```toml
version = 3

[plugins."io.containerd.cri.v1.images".registry]
  config_path = "/etc/k0s/containerd.d/certs.d"
```

如果已配置仓库目录，可以直接使用。较早版本的配置格式请参阅 [k0s 文档](https://docs.k0sproject.io/stable/runtime/#configuring-oci-registry-mirrors)。如果使用外部 CRI 运行时，请按相应运行时的文档配置。

## containerd 和 k0s 的 hosts.toml 配置

在 `config_path` 下为每个上游仓库单独创建一个文件，例如 `quay.io/hosts.toml`。对于 Docker Hub，目录名为 `docker.io`，`server` 的值为 `https://registry-1.docker.io`。以下 Quay 示例允许在镜像加速器不可用时回退到原始仓库。

```toml
server = "https://quay.io"

[host."https://mirror.example.com"]
  capabilities = ["pull", "resolve"]

  [host."https://mirror.example.com".header]
    Authorization = "Basic REPLACE_WITH_BASE64"
```

将 `REPLACE_WITH_BASE64` 替换为 `reader:password` 的 Base64 编码。编码前，字符串末尾不能有换行符。只在 Retriever 对应的主机配置节中设置该请求头。Base64 可以轻易解码，因此需要将文件权限设为 `0600`。如果已明确关闭镜像服务的身份验证，请删除整个嵌套的 `header` 配置节。

授予 `resolve` 权限后，节点会信任镜像服务对标签与摘要（digest）对应关系的解析。为了让部署结果可预测，建议按摘要固定镜像。若禁止直接访问原始仓库，仅把 Retriever 排在首位仍会允许回退。此时应按 containerd 文档的说明，将 Retriever 设为每个仓库唯一的 `server`，并将相应参数放在配置文件顶层。也可以在 PodSpec 中直接指定 Retriever 主机名。

## Podman 和 CRI-O

Podman 允许在镜像名中直接写明镜像加速器的地址。

```sh
podman login --username reader mirror.example.com
podman pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

若要保留原始镜像名，[containers/image](https://github.com/containers/image/blob/main/docs/containers-registries.conf.5.md) 会从 `registries.conf` 读取镜像加速配置。可以将仓库添加到现有配置中。如果没有其他文件定义相同的前缀，也可以创建 `/etc/containers/registries.conf.d/50-retriever.conf`。镜像加速器上的路径需要包含原始仓库地址。

```toml
[[registry]]
location = "quay.io"

[[registry.mirror]]
location = "mirror.example.com/quay.io"

[[registry]]
location = "docker.io"

[[registry.mirror]]
location = "mirror.example.com/docker.io"
```

`ghcr.io` 和 `registry.k8s.io` 的配置方式相同。原始仓库仍可作为备用来源。要禁止直接访问，请用下面的直接映射替换镜像加速配置。

```toml
[[registry]]
prefix = "quay.io"
location = "mirror.example.com/quay.io"
```

[Podman](https://docs.podman.io/en/latest/markdown/podman-login.1.html) 使用执行拉取命令的用户的凭据。若要持久保存凭据，登录和拉取时都应指定 `--authfile`。CRI-O 独立运行。要在节点上启用透明身份验证，需将 `mirror.example.com` 对应的凭据写入 [`global_auth_file`](https://github.com/cri-o/cri-o/blob/main/docs/crio.conf.5.md) 指定的文件。该选项位于 `[crio.image]` 配置节。如果尚未配置凭据，可在装有 Podman 的机器上创建专用文件。

```sh
sudo podman login --authfile /etc/crio/retriever-auth.json --username reader mirror.example.com
sudo chmod 600 /etc/crio/retriever-auth.json
```

```toml
[crio.image]
global_auth_file = "/etc/crio/retriever-auth.json"
```

## 验证拉取路径

在已配置 CRI 的 Kubernetes 节点上，可用 `crictl pull` 测试镜像拉取。使用 `ctr` 时需要明确指定 `--hosts-dir`。如果允许回退到原始仓库，仅凭拉取成功还无法确认请求是否经过镜像服务。可将 Retriever 收到的请求与容器运行时的日志进行比对。
