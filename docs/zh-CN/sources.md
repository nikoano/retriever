# 软件包与文件镜像

[English](../en/sources.md) · [Русский](../sources.md) · [简体中文](sources.md)

请将各客户端配置中的 `mirror.example.com` 替换为镜像服务的域名。在本例中，HTTPS 由同一台主机上单独运行的反向代理处理。反向代理必须转发 `Authorization` 请求头，并原样保留请求路径，包括所有转义字符。Retriever 根据 `publicUrl` 中的外部地址生成归档文件的链接。填写地址时请省略路径和末尾的斜杠。

```yaml
mirror:
  listen: 127.0.0.1:8081
  publicUrl: https://mirror.example.com
  auth:
    password: ${MIRROR_PASSWORD}
  sources:
    helm:
      argo: https://argoproj.github.io/argo-helm/
    fixed:
      node: https://nodejs.org/dist/
upstreams:
  - type: direct
```

Retriever 可通过以下三种方式选择软件源。

- **显式指定路径**。使用通用用户名 `reader`，并在请求中指定 `/maven/org/…` 等路径。
- **使用软件源专用的用户名**。例如，使用 `maven` 的客户端可以直接从镜像服务的根路径请求 `/org/…`。所有用户名共用一个密码。如果用户名与显式指定的路径指向不同的软件源，Retriever 会拒绝请求。
- **自动识别**。Retriever 能识别 GitHub 发布附件、部分 Maven 构件、Go 模块和 NuGet 请求。如果只配置了一个 Helm 仓库，可通过 `/index.yaml` 访问其索引。如果客户端需要请求多种类型的文件，或每个域名只能保存一组凭据，建议显式指定路径。

在私有网络中，可以设置 `mirror.auth.enabled: false`。此时，npm 和 PyPI 必须显式指定路径前缀。通过 HTTPS 进行身份验证时，请将密码保存在客户端的凭据存储中，或保存在仅文件所有者可读的文件中。请勿在源代码和 URL 中包含密码。

## 独立软件源与发布

共享镜像仍为只读。如需使用各自的账号或发布软件包，请在 `mirror.sources.<格式>.<名称>` 下添加对象。名称仅用作配置键，客户端连接独立地址的根路径。`helm` 和 `fixed` 仍可使用普通 URL 字符串，原有共享镜像路径不变。

```yaml
mirror:
  listen: 0.0.0.0:443
  publicUrl: https://mirror.example.com
  tls:
    mode: manual
    cert: /certs/fullchain.pem
    key: /certs/key.pem
  auth:
    password: ${MIRROR_PASSWORD}
  sources:
    oci:
      hub:
        url: https://registry-1.docker.io/
        host: hub.mirror.example.com
        auth: {mode: passthrough}
        push: true
      team:
        url: https://registry.example.org/
        port: 5443
        auth: {mode: passthrough}
        push: true
        tokenUrl: https://registry.example.org/auth
        ca: /certs/team-ca.pem
        allowedIps: [10.20.0.4/32]
    maven:
      releases:
        url: https://nexus.example.org/repository/releases/
        port: 5444
        auth:
          mode: service
          username: reader
          password: ${NEXUS_PASSWORD}
    npm:
      team:
        url: https://npm.example.org/
        host: npm.mirror.example.com
        auth: {mode: passthrough}
        push: true
upstreams:
  - type: direct
```

每个对象必须且只能选择以下一个字段。同一实例可同时使用这两种方式。

- `host` 为使用镜像主端口的完整小写域名。请配置 DNS，并使用覆盖主域名及所有附加域名的同一张 `manual` 证书。
- `port` 在 `listen` 的 IP 上监听额外端口，域名沿用 `publicUrl`。例如 Maven 的地址为 `https://mirror.example.com:5444/`。请映射额外的容器或 Service 端口。如果所有独立源都使用端口且外部可访问 443 端口，也可使用 `tls.mode: auto`。

独立源要求两端均使用 HTTPS。客户端 TLS 由 Retriever 终止，负载均衡器可使用 TCP 透传。仅使用共享镜像时仍可在外部 TLS 终止代理后使用 HTTP 监听。配置独立源后，`Host` 必须与对外域名和端口匹配。未知地址或端口不匹配返回 HTTP 421。

| `auth.mode` | 客户端登录 | 发送给上游的凭据 |
|---|---|---|
| `anonymous`（默认） | 启用验证时使用镜像密码 | 无 |
| `service` | 必须使用镜像密码 | Basic 的 `username` 和 `password` 或 Bearer `token`。Cargo 和 RubyGems 直接使用原始令牌 |
| `passthrough` | 使用上游账号 | 客户端的授权信息。是否允许匿名读取由上游决定 |

使用 `service` 时，所有知道镜像密码的客户端都获得相同的读取权限。请仅给服务账号必要权限。使用 `passthrough` 时不会验证镜像密码。不同账号应使用独立地址。Retriever 在处理 HTTPS 时可以看到凭据，请勿向透传地址发送镜像令牌。所有独立源均跳过磁盘缓存，响应标记为 `private, no-store`。

`url` 指定 HTTPS 仓库根路径，不含凭据、查询参数或片段。对于内部服务器，可在 `allowedIps` 中填写 CIDR 列表。此时所有解析出的服务器地址，包括令牌服务和上传目标，都必须属于这些网络。未设置时只允许公网 IP。`ca` 指定的 PEM 文件替换内置根证书，仍验证主机名。客户端需信任镜像证书。

每个独立端口在[统计面板](dashboard.md)中单独显示。使用同一端口的域名共用该端口的计数。

### 发布

写入要求 `auth.mode: passthrough`、`push: true` 且账号具备相应的上游权限。默认为 `push: false`。禁止 DELETE。若上游允许，写入可能覆盖已有标签或版本。Retriever 不存储发布的制品，写入中断时也不会自动重试。

| 格式 | URL 和客户端 |
|---|---|
| `oci` | [Docker 和 Helm OCI](containers.md)。使用仓库根地址，不带 `/v2/` |
| `maven`、`gradle` | `url` 指向具体仓库目录。使用 `mvn deploy` 或 `gradle publish` 时配置独立地址并启用写入。示例中的 Maven 仅允许读取 |
| `npm` | 使用仓库根地址。包含 Base64 压缩包的 JSON 发布文档不得超过 64 MiB |
| `pypi` | 基地址不含 `/simple/`。pip 使用 `/simple/`，Twine 向 `/` 发送 POST。若上传地址不同，请设置完整的 `uploadUrl` |
| `cargo` | 稀疏索引的 `config.json` 位于根目录或 `/index/` 下，发布地址为 `/api/v1/crates/new` |
| `nuget` | 索引与发布共用同一根地址。支持带 `X-NuGet-ApiKey` 的 PUT，路径为 `/api/v2/package` 或 `/v2/package` |
| `gems` | 向 `/api/v1/gems` 发送 POST |

对于上述 npm 示例，请在 `.npmrc` 中设置地址和令牌。只在已准备好发布的软件包目录中执行发布命令。

```ini
@example:registry=https://npm.mirror.example.com/
//npm.mirror.example.com/:_authToken=${NPM_TOKEN}
```

```sh
npm publish --registry=https://npm.mirror.example.com/
```

使用 HTTP 索引的 `helm`、`fixed`、`go`、`composer`、`debian`、`ubuntu`、`alpine`、`rpm` 和 `github` Releases 下载路径仅支持读取。请使用独立仓库根路径，元数据中的包和 API 链接必须位于所配置的基地址内。不支持外部目录、交互式浏览器登录和任意发布 API。若软件包涉及多个域名，请用实际客户端测试完整下载流程。

## 端点

| 相对于根目录的路径 | 软件源专用用户名 | 内容 |
|---|---|---|
| `/maven/` | `maven` | Maven Central |
| `/gradle/` | `gradle` | 提供 Maven 格式的 Gradle 插件门户 |
| `/gradle-distributions/` | `gradle-distributions` | Gradle Wrapper 使用的发行包及校验和 |
| `/npm/` | `npm` | npm 公共仓库的元数据和 tar 归档文件 |
| `/pypi/simple/` | `pypi` | HTML 和 JSON 格式的 PyPI Simple API，以及来自 files.pythonhosted.org 的文件 |
| `/helm/argo/` | `helm-argo` | 示例中的 HTTP Helm 仓库 |
| `/cargo/` | `cargo` | crates.io 稀疏索引和归档文件 |
| `/go/` | `go` | proxy.golang.org |
| `/nuget/v3/index.json` | `nuget` | NuGet v3 索引、元数据和 nupkg 文件 |
| `/gems/` | `gems` | RubyGems |
| `/composer/` | `composer` | 来自 Packagist 的 Composer 2 元数据和 GitHub zipball 归档文件 |
| `/debian/`, `/debian-security/` | `debian`, `debian-security` | Debian 软件包和安全更新 |
| `/ubuntu/`, `/ubuntu-security/`, `/ubuntu-ports/` | `ubuntu`, `ubuntu-security`, `ubuntu-ports` | Ubuntu 软件包、安全更新和其他架构的移植版 |
| `/alpine/` | `alpine` | Alpine APK |
| `/rpm/` | `rpm` | `/pub/fedora/linux/` 下的 Fedora 软件包 |
| `/github/` | `github` | GitHub 发布附件 |
| `/fixed/node/` | `fixed-node` | 示例中的 Node.js 文件 |

### GitHub Releases 与固定来源

下载 GitHub 发布附件时，只需替换 GitHub 的主机名。在以下示例中，`curl` 会提示输入密码。

```sh
curl -fu reader -O https://mirror.example.com/argoproj/argo-helm/releases/download/argo-cd-8.5.7/argo-cd-8.5.7.tgz
curl -fu reader -O https://mirror.example.com/fixed/node/v22.0.0/SHASUMS256.txt
```

Retriever 支持 `/<owner>/<repo>/releases/download/<tag>/<file>` 和 `/<owner>/<repo>/releases/latest/download/<file>`。链接必须指向单个发布附件。不支持指向分支或 Git 目录树中文件的链接。

对于其他静态文件站点，请将 `mirror.sources.fixed.<name>` 设置为目标目录的 HTTPS URL。Retriever 会将请求路径的剩余部分附加到此 URL。客户端无法更改目标地址、传入查询字符串或跟随重定向访问该目录以外的资源。Retriever 原样转发文件。所有镜像服务用户都能访问该目录，请勿在其中存放私密数据。

当路径同时匹配 GitHub Releases 和已配置的 `/fixed/<名称>/` 或 `/helm/<名称>/` 时，已配置的源优先。访问 GitHub 时请显式指定前缀，例如 `/github/fixed/node/releases/download/v1/test.bin`。

## 同一主机上的多个用户名

如果只使用一台镜像主机，建议使用 `reader` 和共享密码，并显式指定 `/npm/`、`/pypi/simple/`、`/maven/`、`/gradle/` 等路径。如果客户端只接受根 URL，并且只用它访问一个软件源，可使用该软件源的专用用户名。

Basic 身份验证中的用户名用于选择软件源，无法将访问权限限定到某个仓库。`reader` 和 `admin` 的权限相同。Bearer 令牌和 Cargo 令牌都只包含密码，因此由路径决定使用哪个软件源。OCI 请使用通用用户名。如果专用用户名与显式路径冲突，Retriever 会返回 HTTP 400。若使用专用用户名访问 `/v2/`，则返回 403。密码错误或用户名未知时返回 401。

以下结果仅适用于测试时使用的客户端版本和凭据存储方式。所有请求都发往同一台主机的同一个端口。

| 客户端 | 测试结果 | 建议 |
|---|---|---|
| curl 8.5.0 和 pip 25.1 | 在共享的凭据文件中为同一台主机配置两个 `machine` 条目时，curl 会读取 `.netrc` 中的第一个条目，pip 会读取最后一个。交换条目顺序后，两个客户端使用的用户名都会改变。 | 只保留一个 `machine` 条目，用户名设为 `reader`。在 URL 中指定软件源。 |
| npm 11.19.1 | 在 `.npmrc` 中，`/npm/` 的 Basic 凭据优先于根路径的凭据。重复设置 `_auth` 时，最后一项生效。使用 `_authToken` 时，npm 发送 Bearer 令牌。 | 将令牌的作用范围限定为 `//mirror.example.com/npm/`。 |
| Maven 3.8.7 | 两次运行时使用不同的仓库 ID，即使从同一个 URL 获取相同的父 POM，Maven 也会从 `settings.xml` 中读取不同的用户名。 | 为各个 `server` 设置不同的 ID。如果使用镜像，ID 应与镜像 ID 一致。 |
| Gradle 9.7.1 | 同一次构建中，两个 URL 相同的仓库发送 HEAD 请求时使用了不同的用户名，两个 GET 请求却使用了同一个用户名。设置不同的路径前缀后，每个请求都使用了预期的用户名。 | 为依赖项和插件分别指定带有 `/maven/` 和 `/gradle/` 前缀的 URL。 |
| Helm 3.19.0 | 指向同一 URL 的两个 HTTP 仓库以不同名称分别保存了登录凭据。执行 `helm repo update` 时，向同一路径 `/index.yaml` 发出的请求中出现了两个用户名。 | 为每个仓库分配不同的名称。OCI 使用容器镜像仓库的设置。 |
| Docker CLI 29.10.0 | 使用全新配置且未启用凭据助手时，以 `admin` 登录会覆盖 `reader` 对应的凭据。两者在 `auths` 中共用同一个地址。 | 用通用用户名执行一次 `docker login`，在[镜像名称](containers.md)中指定镜像仓库。 |

[本地测试](../../tests/logins.py)需要 Linux、Python 3 和隔离的网络环境。测试按需使用 `unshare` 和 `ip`，遵循与负载测试相同的[网络隔离规则](../../tests/load.zh-CN.md#网络隔离)。请在仓库根目录执行以下命令。

```sh
cargo build --release --locked
python3 tests/logins.py --binary target/release/retriever
```

默认情况下，测试会运行在 `PATH` 中找到的客户端。也可以通过 `--clients curl pip npm helm mvn gradle docker` 明确指定客户端。Docker CLI 需要 `openssl`，Maven 和 Gradle 需要 JDK。测试使用临时配置和随机密码。Retriever 根据用户名在同一路径提供两个预先加载的对象，并支持通过 HTTPS 进行 Docker 登录。测试还会检查应被拒绝的请求。其他客户端访问本地模拟仓库。该仓库检查 `Authorization` 请求头，仅报告请求方法、路径以及测试用户名或 Bearer 身份验证方式。遇到重复条目时，测试会报告客户端实际选用的条目。不同版本的选择可能有所不同。

## 客户端配置

### Maven 和 Gradle

请在已有的 `mirrors` 和 `servers` 节点下添加以下条目。配置文件位于 `~/.m2/settings.xml`。镜像 ID 和服务器 ID 必须一致。

```xml
<settings>
  <mirrors>
    <mirror>
      <id>retriever</id>
      <mirrorOf>central</mirrorOf>
      <url>https://mirror.example.com/maven/</url>
    </mirror>
  </mirrors>
  <servers>
    <server>
      <id>retriever</id>
      <username>reader</username>
      <password>${env.MIRROR_PASSWORD}</password>
    </server>
  </servers>
</settings>
```

对于 Gradle，请在 `settings.gradle.kts` 中配置插件仓库和依赖仓库。

```kotlin
pluginManagement {
    repositories {
        maven("https://mirror.example.com/gradle/") {
            credentials {
                username = "reader"
                password = System.getenv("MIRROR_PASSWORD")
            }
        }
    }
}
dependencyResolutionManagement {
    repositories {
        maven("https://mirror.example.com/maven/") {
            credentials {
                username = "reader"
                password = System.getenv("MIRROR_PASSWORD")
            }
        }
    }
}
```

在 `gradle-wrapper.properties` 中修改 Gradle Wrapper 的 URL 时，请保留当前版本的归档文件名及已核实的 `distributionSha256Sum`。示例地址为 `distributionUrl=https\://mirror.example.com/gradle-distributions/gradle-8.14.2-bin.zip`。请[单独配置 Wrapper 身份验证](https://docs.gradle.org/current/userguide/gradle_wrapper.html#sec:authenticated_download)。

### npm 和 pip

在用户级 `.npmrc` 中将令牌的作用范围限定为仓库路径。

```ini
registry=https://mirror.example.com/npm/
//mirror.example.com/npm/:_authToken=${MIRROR_PASSWORD}
```

共享镜像地址仅供读取。发布软件包需要使用设置了 `auth.mode: passthrough` 和 `push: true` 的独立 npm 源。镜像服务不支持 `npm login` 或提交 `npm audit` 报告。如果锁文件中包含其他主机的 URL，客户端可能会绕过镜像直接下载依赖项。

改写后的 npm 元数据没有 `ETag`。当上游仓库对 GET 或 HEAD 请求返回 HTTP 200 时，若 `If-Match` 指定了具体的标签，Retriever 会返回 412。若请求包含 `If-None-Match: *`，则返回 304。使用 `If-Match: *` 或在 `If-None-Match` 中指定具体标签都不会改变响应状态码。

对于 pip，请将凭据保存在 `~/.netrc` 中，并将文件权限设为 `0600`。条目示例为 `machine mirror.example.com login reader password <password>`。Windows 上的文件名为 `_netrc`。以下命令只下载指定的软件包，跳过其依赖项。

```sh
python3 -m pip download --index-url https://mirror.example.com/pypi/simple/ --no-deps pip
```

在 PyPI 的 HTML 索引中，Retriever 只改写 `a`、`area`、`link` 和 `base` 元素中 `href` 属性的链接。普通文本、注释、脚本内容和 `data-href` 等其他属性均保持原样。

### Helm

```sh
printf '%s' "$MIRROR_PASSWORD" | helm repo add retriever-argo https://mirror.example.com/helm/argo/ --username reader --password-stdin
helm pull retriever-argo/argo-cd --version 8.5.7
```

每个软件源都有独立的索引。Retriever 会重写指向配置目录中归档文件和 GitHub 发布附件的链接，并过滤掉没有匹配链接的版本。重写索引会使 `index.yaml` 的签名失效。归档文件保持原样。

### Argo CD

要使用下面的 HTTP Chart 示例，请将 `podinfo: https://stefanprodan.github.io/podinfo/` 添加到 `mirror.sources.helm` 下，然后在 Argo CD 中创建仓库 Secret 和 Application。请通过项目的密钥管理系统提供密码。如果镜像服务的证书由内部证书颁发机构签发，请以镜像服务的主机名为键，将受信任的 CA 证书添加到 [argocd-tls-certs-cm](https://argo-cd.readthedocs.io/en/stable/operator-manual/declarative-setup/#repositories-using-self-signed-tls-certificates-or-are-signed-by-custom-ca) 中。

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: retriever-podinfo
  namespace: argocd
  labels:
    argocd.argoproj.io/secret-type: repository
type: Opaque
stringData:
  type: helm
  name: retriever-podinfo
  url: https://mirror.example.com/helm/podinfo/
  username: reader
  password: REPLACE_ME
---
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: podinfo
  namespace: argocd
spec:
  project: default
  source:
    repoURL: https://mirror.example.com/helm/podinfo/
    chart: podinfo
    targetRevision: 6.7.1
    helm:
      values: |
        replicaCount: 1
  destination:
    server: https://kubernetes.default.svc
    namespace: app
  syncPolicy:
    automated: {}
```

本例假定 `app` 命名空间已存在，且 Argo CD 项目允许使用指定的源和目标。如果部署到其他集群，请将 `destination.server` 设置为该集群在 Argo CD 中注册的地址。

要通过 **OCI** 使用同一个 Chart，请将 `stringData.url` 和 `spec.source.repoURL` 均设为 `mirror.example.com/ghcr.io/stefanprodan/charts`，省略协议前缀。将 `enableOCI: "true"` 添加到 `stringData` 中，并保留 `type: helm`。OCI 无需配置 `mirror.sources.helm`。

Argo CD 通过镜像服务下载 Chart。渲染后的清单中引用的容器镜像由各节点的容器运行时拉取。请[单独配置容器运行时的镜像加速](containers.md)。

### Cargo 和 Go

对于 Cargo，请将以下配置添加到 `~/.cargo/config.toml`。

```toml
[source.crates-io]
replace-with = "retriever"

[source.retriever]
registry = "sparse+https://mirror.example.com/cargo/"

[registries.retriever]
index = "sparse+https://mirror.example.com/cargo/"
credential-provider = "cargo:token"
```

将 `CARGO_REGISTRIES_RETRIEVER_TOKEN` 设置为 Cargo 仓库令牌。对于 Go，请使用 `.netrc` 并设置 `GOPROXY=https://mirror.example.com/go/`。保留 `GOSUMDB` 的默认设置时，Retriever 会通过同一上游将校验和请求转发给 `sum.golang.org`。Go 客户端会自行验证响应。

### NuGet、RubyGems 和 Composer

将 `https://mirror.example.com/nuget/v3/index.json` 添加到 NuGet 软件源列表，并为该软件源配置用户名和密码。即使关闭了身份验证，也请使用 HTTPS，因为 NuGet 获取签名验证元数据时可能会拒绝使用 HTTP。

对于 RubyGems，请使用 `https://mirror.example.com/gems/` 作为软件源。对于 Composer 2，请配置类型为 `composer` 的仓库，将 URL 设为 `https://mirror.example.com/composer/`，并为镜像服务的域名配置 HTTP Basic 凭据。Composer 需要 PHP ZIP 扩展或 unzip 工具才能通过镜像下载归档文件，否则它可能会改为直接从 Git 克隆。

### 系统软件包

只需修改客户端配置中的基础 URL。请保留现有的发行版名称、架构、组件和签名验证设置。

- **Debian 上的 APT** 使用 `https://mirror.example.com/debian/` 和 `https://mirror.example.com/debian-security/`。如需身份验证，请将镜像服务域名对应的凭据保存在 `/etc/apt/auth.conf.d/` 下的文件中，并将文件权限设为 `0600`。
- **APK** 使用 `https://mirror.example.com/alpine/v3.24/main`。如果客户端不支持身份验证，请在私有网络中部署专用的镜像服务。
- **Fedora 上的 DNF** 使用 `baseurl=https://mirror.example.com/rpm/releases/$releasever/Everything/$basearch/os/`。请将相应仓库配置中的 `metalink` 替换为此处的 `baseurl`。

## 限制

- Retriever 在内存中处理需要重写的元数据。每份文档最大为 64 MiB，gzip 解压后也不能超过这一上限。软件包和归档文件均以流式方式传输。
- 配置镜像服务后，Git 依赖项的 URL、安装脚本中的下载地址和锁文件中的任意 URL 都会保持原样。
- Composer 支持 GitHub zipball 链接。访问其他归档站点、审计服务以及克隆 Git 仓库时可能仍需直连。
- 出站连接的权限、镜像客户端的凭据和软件源的访问权限各自独立验证。内置软件源用于访问公开的软件包。
