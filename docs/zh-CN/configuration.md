# 配置 Retriever

[English](../en/configuration.md) · [Русский](../configuration.md) · [简体中文](configuration.md)

[配置示例](../../examples/configs/README.zh-CN.md)为每种使用场景提供了完整的 YAML 文件和对应的环境变量列表。请在仓库根目录执行本指南中的命令。

## 命令

```sh
retriever generate-config
retriever check --config examples/configs/socks.yaml
retriever run --config examples/configs/socks.yaml
retriever health --config examples/configs/socks.yaml
retriever doctor --config examples/configs/socks.yaml --url https://repo.maven.apache.org/maven2/
```

- `generate-config` 输出运行本地 SOCKS5 代理所需的最小 YAML 配置。
- `check` 检查配置、密钥文件、证书以及 SSH 主机密钥记录。检查期间不会建立网络连接。
- `run` 在同一个进程中启动所有已配置的服务。发送 SIGTERM 或按 Ctrl+C 可让进程[优雅关闭](#优雅关闭)。
- `health` 检查本地 TCP 端口。对于本地隧道，命令会在进程所在网络命名空间的 `/proc/self/net/tcp` 或 `/proc/self/net/tcp6` 中查找处于监听状态的套接字，因此需要访问 procfs。检查时不会打开通往目标的隧道，也不会测试远端服务器的连通性。对于没有本地监听端口的出口，可用 `doctor` 检查。
- `doctor` 加载配置，依次通过每个出口建立 TLS 连接并发送 HTTP HEAD 请求。默认请求地址为 `https://registry-1.docker.io/v2/`。Docker Hub 返回 401 表示服务器可达且需要身份验证。5xx 响应视为错误。要检查其他镜像仓库，请提供不含敏感信息的 HTTPS 地址。

在主机上安装后，如果安装脚本成功创建了符号链接，就可以用短命令 `retr` 代替 `retriever`。详见[安装指南](install.md)。

## 配置方式

可通过 `-c`、`--config` 或环境变量 `RETR_CONFIG` 指定 YAML 文件路径。也可完全通过环境变量配置。未配置的服务默认关闭。需要出站连接时，必须显式指定 `upstreams` 列表。

```sh
RETR_SOCKS__LISTEN=127.0.0.1:1080 \
RETR_UPSTREAMS='[{type: direct}]' \
retriever run
```

环境变量名中，双下划线分隔不同层级的字段，单下划线分隔驼峰式字段名中的单词。例如，`RETR_MIRROR__PUBLIC_URL` 对应 `mirror.publicUrl`。YAML 字符串支持用 `${NAME}` 引用环境变量。用于替换的变量名应避免使用 `RETR_` 前缀。如果引用的变量未设置，Retriever 会报错。

Retriever 先读取 YAML 文件并替换变量，再应用 `RETR_*` 环境变量，最后应用 `--set path=value` 和显式指定的命令行选项。覆盖数组时会替换整个数组。其他进程可能看到命令行参数，建议通过限制了访问权限的文件或环境变量传递密码。

解析完 `RETR_UPSTREAMS` 列表后，Retriever 会在 SSH 字段 `privateKeyContent`、`knownHostsContent` 和 `serverHostKey` 中展开 `${NAME}`。在 `RETR_SERVER` 中，`hostKeyContent` 和 `authorizedKeysContent` 也支持这种写法。直接设置 `RETR_SERVER__HOST_KEY_CONTENT` 和 `RETR_SERVER__AUTHORIZED_KEYS_CONTENT` 时，Retriever 按原文读取并保留换行。详见 [SSH 密钥配置](ssh.md#在-yaml-和环境变量中配置密钥)。

### 优雅关闭

收到 SIGTERM 或按下 Ctrl+C 后，Retriever 停止接收新连接，关闭空闲的 HTTP 长连接，并等待正在进行的传输完成，其中包括通过 SSH 通道的传输。默认最多等待 30 秒，超时后关闭剩余连接。再次发送 SIGTERM 或按 Ctrl+C 会立即结束等待。

可通过 YAML 顶层字段 `shutdownTimeout`、环境变量 `RETR_SHUTDOWN_TIMEOUT` 或 `run`、`check`、`health`、`doctor` 的 `--shutdown-timeout` 选项设置等待时间。默认值为 `30s`，设为 `0s` 可立即关闭。服务管理器或容器运行时在强制终止进程前应留出比该值更长的时间。

## 监听地址与出站连接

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

`listen` 指定监听的 IP 地址和端口。SOCKS5 和 HTTP 代理监听非回环地址时必须配置用户名和密码。SOCKS5 支持 TCP CONNECT，还可启用 [UDP ASSOCIATE](udp.md)。`socks.udp` 默认为 false。HTTP 代理接受携带绝对 HTTP URL 的请求，并支持 CONNECT 隧道。

两种代理的客户端都能连接到所选出口可达的任意地址，因此只应允许受信任的客户端访问。普通 SOCKS5 和未加密的 HTTP 代理需要在网络层限制访问。任何能够访问本地 TCP 隧道监听端口的人都能连接到该隧道的固定目标。

Retriever 按列表顺序尝试各个出口。`socks5`、`http`、`https` 类型使用 `address` 指定代理地址，还可以配置 `auth`。使用 `https` 时，与 HTTP 代理之间的连接由 TLS 保护。`ssh` 类型的配置见 [SSH 指南](ssh.md)。如需允许直连，请显式添加 `type: direct`。

连接失败时，Retriever 会尝试下一个出口。如果与 HTTP 或 SOCKS5 代理本身的 TCP 连接失败，且列表中还有其他可选出口，Retriever 会在接下来的 5 秒内跳过这个代理。连接某个目标失败不会改变其他请求的出口顺序。SSH 连接池自行管理重连。

新请求到达时，Retriever 会重试。仓库返回 401 或 404 等状态码不会触发出口切换。已建立的数据流继续使用原出口。下载中断后，客户端需要重新发起请求。

## 监控

指标监听端口默认关闭。可通过 `--metrics-listen 127.0.0.1:9091`、`metrics.listen` 或 `RETR_METRICS__LISTEN` 启用独立端口上的 [Prometheus 指标接口](metrics.md)，路径为 `/metrics`。监听非回环地址时，必须指定 `metrics.auth.username` 和 `metrics.auth.password`。`metrics.tls` 的配置方式与 HTTP 代理相同。每个启用自动 TLS 的监听端口都需要独立的域名。

## 镜像服务与 TLS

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

- `auto` 通过 ACME 申请 Let’s Encrypt 证书，并使用 TLS-ALPN-01 验证域名。必须能从互联网通过 TCP 443 端口访问 Retriever。如果流量转发到了其他本地端口，请在 `listen` 中指定转发后的端口。申请测试证书时，设置 `staging: true` 并使用独立目录。Retriever 直接连接 ACME 服务器。ACME 状态和密钥应保存在受保护的持久化目录中，只允许服务账户写入。
- `manual` 使用 `cert` 和 `key` 分别指定 PEM 格式的证书链和私钥文件路径。替换文件后需要重启 Retriever。
- `off` 是默认模式。如果由外部服务器终止 TLS，请将 `publicUrl` 设为对外提供服务的 HTTPS 地址，并限制对内部端口的访问。

从 0.1.1 起，`auto` 模式下新签发的证书使用 ECDSA P-256 密钥。证书有效期过了三分之二时，Retriever 开始续期。从 0.1.0 升级时，请保留 `tls.directory` 指定的 ACME 目录及其内容。Retriever 会读取已有的 P-384 证书和 ACME 账户密钥。续期后，Retriever 使用新的证书文件。包含旧私钥的原文件仍保留在同一目录下。

`http` 监听端口也支持相同的 `tls` 配置。如果 HTTP 代理和镜像服务都使用 `auto`，需要为两者分配不同的域名，并将各域名的 TLS-ALPN-01 验证请求转发到相应的监听端口。若要共用域名，可以在外部终止 TLS 或手动指定证书。

镜像服务的公开地址必须采用规范形式，不含路径和末尾斜杠。建议使用独立域名，避免与其他应用共用域名或 Cookie。镜像服务默认要求密码。`reader` 和 `admin` 拥有相同的只读权限。支持 HTTP Basic 身份验证、Bearer 令牌和 Cargo 令牌。所有镜像用户都能访问全部已配置的来源，因此请勿接入私有仓库。

Retriever 不会将镜像密码转发给外部来源。启用身份验证后，返回给客户端的响应包含 `Cache-Control: private, no-store` 和 `Vary: Authorization`。请关闭镜像服务前端的共享 HTTP 缓存，并清除之前缓存的响应。Retriever 的内置缓存仍可正常使用。

只有镜像服务支持匿名读取选项。设置 `mirror.auth.enabled: false`、`RETR_MIRROR__AUTH__ENABLED=false` 或 `--no-auth` 中的任意一项即可启用。此时应在网络层限制镜像服务的访问范围。镜像服务拒绝向任意目标发起 CONNECT 的请求和所有写入操作。

镜像服务通过 HTTPS 访问来源并跟随允许的重定向。它使用本地 DNS 解析主机名，确认解析结果为公网 IP 后，连接到经过验证的地址，并保留原始 Host 请求头和 TLS 服务器名称。因此，即使通过 SOCKS5 或 SSH 出站，镜像服务仍需要可用的本地 DNS。使用普通代理时，可由远端解析目标主机名。

### 本地测试 ACME

测试要求 `PATH` 中有 `openssl`、`curl` 和 [Pebble 2.10.3](https://github.com/letsencrypt/pebble/releases/tag/v2.10.3) 可执行文件。在项目根目录运行即可，无需 root 权限。

```sh
cargo test --locked --bin retriever proxy::acme_test::issue_restart_renew -- --ignored --nocapture
```

测试会在回环地址上启动本地证书颁发机构（CA），并完成对 `localhost` 的 TLS-ALPN-01 验证。CA 签发有效期为 30 秒的证书后，测试会使用同一个 ACME 目录重启 TLS 监听，核对保存的证书，等待自动续期，再检查更新后的文件和账户密钥。

客户端同时验证证书链和服务器名称。临时根证书仅在测试中受信任。要验证外部 DNS 和 TCP 443 端口的可达性，需要使用真实域名，在 `staging` 模式下另行测试。

## 磁盘缓存

运行此示例需要设置环境变量 `MIRROR_PASSWORD`，并拥有当前目录的写入权限。

```sh
retriever run -c examples/configs/mirror-local.yaml --cache --cache-max-size 2GiB --cache-ttl 7d
```

对应的配置字段是 `cache.enabled`、`cache.maxSize` 和 `cache.ttl`。`cache.directory` 的默认值为 `./cache`。每个进程都需要独立的缓存目录。

至少要为缓存容量或生存时间（TTL）设置一个正值，也可以同时设置两项。容量以字节为单位，也可使用 KB、MB、GB、KiB、MiB 或 GiB 后缀。只设置 TTL 无法防止磁盘写满。Retriever 不会缓存带有 `Set-Cookie` 的响应，因此，如果 CDN 设置了 Cookie，同一个公开软件包可能会被下载多次。

同一实例的所有来源共享缓存。容量上限按文件逻辑大小计算，包括数据、元数据和为正在下载的文件预留的空间。还需为文件系统开销和仍处于打开状态的文件留出磁盘空间。缓存写满时，Retriever 优先淘汰最久未使用的条目。TTL 从写入完成时开始计算。来源返回的 `Cache-Control` 和 `Expires` 响应头可以缩短保留时间。

对于大小未知的响应、部分响应、超过缓存容量上限的文件和可变索引，Retriever 直接流式传输，不写入磁盘。OCI 缓存按摘要（digest）保存单个对象。多个客户端同时请求同一缓存键时，后续请求最多等待 30 秒，让首个请求完成缓存写入。超时后，客户端可能各自下载该文件。缓存中仅保留一份副本。磁盘写入失败不会中断向客户端传输数据。

Retriever 最多同时改写两个请求的元数据。连接到源站前，Retriever 会等待最多 10 秒，以便获得处理资源。若此时仍有两个请求在处理中，则返回 HTTP 503。原始输入、解压后的响应和改写结果各自的大小上限都是 64 MiB。解析器的数据结构和网络缓冲区还会额外占用内存。

流式传输制品时，Retriever 最多等待 90 秒以接收来源的下一个数据块。等待客户端恢复读取的时间不计入超时。

命中缓存时，Retriever 会检查内部记录头和文件长度。如果条目缺失或损坏，Retriever 会释放其占用的空间，供重新下载时使用。写入 OCI 层时会校验 SHA-256，读取时不会对整个文件重新计算哈希。

缓存无法保证离线恢复。客户端仍可能需要最新的标签、索引或身份验证。
