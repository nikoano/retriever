# 配置 Retriever

[English](../en/configuration.md) · [Русский](../configuration.md) · [简体中文](configuration.md)

[配置示例](../../examples/configs/README.zh-CN.md)为每种使用场景提供了完整的 YAML 文件和对应的环境变量列表。请在仓库根目录执行本指南中的命令。

## 命令

```sh
retriever licenses
retriever generate-config
retriever uuid
retriever reality-keypair
retriever check --config examples/configs/socks.yaml
retriever run --config examples/configs/socks.yaml
retriever health --config examples/configs/socks.yaml
retriever doctor --config examples/configs/socks.yaml --url https://repo.maven.apache.org/maven2/
```

- `licenses` 输出可执行文件中包含的许可证声明。
- `generate-config` 输出运行本地 SOCKS5 代理所需的最小 YAML 配置。
- `uuid` 生成随机的第 4 版 UUID。`reality-keypair` 输出 [REALITY](vless.md) 的密钥对和短 ID。只有服务端需要私钥。
- `check` 检查配置、密钥文件、证书以及 SSH 主机密钥记录。检查期间不会建立网络连接。
- `run` 在同一个进程中启动所有已配置的服务。发送 SIGTERM 或按 Ctrl+C 可让进程[优雅关闭](#优雅关闭)。
- `health` 检查本地 TCP 端口。对于本地隧道，命令会在 `/proc/self/net/tcp` 或 `/proc/self/net/tcp6` 中查找处于监听状态的套接字，因此需要访问 procfs。对于[远程端口转发](ssh.md#远程端口转发)，命令会向正在运行的实例确认 SSH 会话是否仍然连接，以及所有远程端口是否均已注册。即使没有本地监听端口也可以检查。检查 `reverse` 时，请使用与 `retriever run` 相同的配置、UID 和 Linux 网络命名空间。检查不会连接到隧道的目标服务。启用 SmartDNS 时，命令会检查已配置的 DoT、DoH 和 SNI 的 TCP 端口是否可达。DNS 应答和证书需要单独验证。
- `doctor` 加载配置，依次通过每个出口建立 TLS 连接并发送 HTTP HEAD 请求。默认请求地址为 `https://registry-1.docker.io/v2/`。Docker Hub 返回 401 表示服务器可达且需要身份验证。5xx 响应视为错误。要检查其他镜像仓库，请提供不含敏感信息的 HTTPS 地址。优先使用镜像服务的 [DNS 策略](#dns)。如果未配置镜像服务且启用了 `smartDns`，则使用 SmartDNS 的策略。其余情况使用普通代理的策略。该命令不检查客户端发来的请求。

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

### 通过 Telegram 临时配置

可以使用[机器人向导](telegram.md)中的按钮创建配置或导入 YAML。应用配置或恢复启动配置时，服务会重启、现有连接会断开，统计信息也会重置。临时配置仅保存在内存中，恢复启动配置或重启进程后失效。机器人继续使用启动时的 `telegram` 配置和通信路径。发布自定义网站前，请确认所选目录中只有公开文件。

在私聊中使用 Doctor 检查草稿中的出口。每次应用前，机器人都会自动重新检查。在启动配置中通过 `telegram.doctorUrl` 和 `telegram.rollbackTimeout` 指定检查地址和可选的试用时长。默认值为 `https://registry-1.docker.io/v2/` 和 `5m`。取消计时器后，临时配置仅保留在内存中。

单独确认后，可以导出完整的启动配置、临时配置或草稿 YAML。密码、令牌和内嵌密钥会以明文发送到 Telegram。文件路径仍保留为路径。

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

### HTTPS 和 VLESS

[网站和 HTTPS 代理](https.md)可以共用一个端口。启用 `http.site` 需要配置 `http.auth`，并将 `http.tls.mode` 设为 `auto` 或 `manual`。浏览器可以通过 GET 和 HEAD 免密访问网站文件。转发请求和 CONNECT 仍需身份验证。

在 `http.site` 中选择以下一个字段，两者不能同时设置。

- `theme` 选择内置网站。可选值包括 `aggregates`、`timber`、`ceramics`、`native-plants` 和 `architectural-photo`。每个网站都有三种语言的页面。[ceramics 示例](../../examples/configs/proxy-theme.yaml)无需单独准备静态文件目录。
- `directory` 指向包含 `index.html` 的独立公开目录。参见[自定义网站示例](../../examples/configs/proxy-site.yaml)。

[VLESS 服务器](vless.md)使用单独的 `vless.listen` 端口和保密的 `vless.uuid`。客户端上游设置 `type: vless`、格式为 `主机:端口` 的 `address` 以及相同的 `uuid`。支持通过 TCP 传输的 VLESS 0。暂不支持 UDP 和多路复用。

两端应选择相同的传输方式。使用 TLS 时，在服务端将 `vless.tls` 模式设为 `auto` 或 `manual`。使用 REALITY 时，在服务端配置 `vless.reality`，并在客户端上游同时配置 `reality` 和 `serverName`。两种传输方式均可在两端设置 `flow: xtls-rprx-vision` 来启用 Vision。关闭 Vision 时省略 `flow`。

使用常规 TLS 时，VLESS 客户端可通过 IP 连接，并按 `serverName` 指定的域名验证证书。对于 `https` 和基于 TLS 的 VLESS，可使用 `caFile` 指定受信任的 PEM 根证书。这些证书仅替代当前上游的内置根证书。服务器名称验证仍然启用。REALITY 不接受 `caFile`。

## DNS

顶层 `dns` 配置段控制出站连接的域名解析。要接收设备发来的 DNS 查询，请单独配置 [SmartDNS](smart-dns.md)。

| 使用场景 | `mode: auto`（默认） |
| --- | --- |
| 镜像服务通过 `direct` 直连 | 系统 DNS |
| 镜像服务通过 SSH、SOCKS5、HTTP 或 HTTPS 出站 | 通过选定的出口使用 DNS over HTTPS（DoH） |
| 普通代理和本地 TCP 端口转发 | `direct` 使用系统 DNS。其他出口将目标主机名交给远端解析。 |
| SmartDNS | 通过 DoH 转发 DNS 查询并解析 SNI 代理的目标主机名 |

`doh` 模式强制所有出口使用 DoH，包括 `direct`。`system` 模式使用系统 DNS，并将目标 IP 传给上游。这些设置也适用于 SOCKS5 UDP 中的域名。如果 SSH 服务器或代理服务器本身通过主机名配置，在任何模式下连接该服务器都需要系统 DNS。

内置 DoH 服务器的尝试顺序为 `1.1.1.1`、`8.8.8.8`、`1.0.0.1` 和 `8.8.4.4`。DoH 提供商能看到查询的域名。

- `servers` 替换内置列表，至少需要指定一台服务器。
- `additional` 将服务器添加到主列表前面。
- `exclude` 在发出请求前排除指定 IP 上的所有端点或某个具体的 URL。要排除 Cloudflare 的两个内置地址，可以设置 `exclude: [1.1.1.1, 1.0.0.1]`。

地址 `1.1.1.1` 是 `https://1.1.1.1/dns-query` 的简写。如需指定其他路径或端口，请使用包含公网 IP 的 HTTPS URL，服务器证书必须对该 IP 有效。URL 中不能包含凭据、查询参数或片段。

```yaml
dns:
  mode: doh
  servers: [1.1.1.1, 8.8.8.8]
```

```sh
retriever check -c examples/configs/socks.yaml --set dns.mode=doh --set 'dns.servers=[1.1.1.1, 8.8.8.8]'
RETR_DNS__MODE=doh RETR_DNS__SERVERS='[1.1.1.1, 8.8.8.8]' retriever check -c examples/configs/socks.yaml
```

通过环境变量 `RETR_DNS__ADDITIONAL` 和 `RETR_DNS__EXCLUDE` 可以设置附加服务器和排除项。通过 SOCKS5 访问的镜像服务配置请参阅 [YAML](../../examples/configs/mirror-doh.yaml) 和 [ENV](../../examples/configs/mirror-doh.env) 示例。代理的 DNS 列表配置请参阅 [YAML](../../examples/configs/proxy-dns.yaml) 和 [ENV](../../examples/configs/proxy-dns.env) 示例。

每次尝试 DoH 最多等待 4 秒。发生通信故障时，Retriever 会尝试下一台服务器，并在该出口上跳过故障服务器 30 秒。收到 `NXDOMAIN` 响应不会将服务器标记为不可用。连接目标主机前，A 和 AAAA 查询使用选定的出口。每个出口按 TTL 在内存中缓存目标 IP，最长为 300 秒。

DoH 失败时，当前出口不会回退到系统 DNS。如果明确将 `direct` 列为下一个出口，镜像服务在 `auto` 模式下会对该出口使用系统 DNS。如需避免此情况，请使用 `mode: doh`。

镜像服务和 SNI 代理只连接已验证的公网 IP，不会再次解析域名。镜像服务通过 HTTPS 访问来源并跟随允许的重定向时，在 TLS 和 `Host` 请求头中保留原始主机名。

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

`http` 监听端口也支持相同的 `tls` 配置。如果 HTTP 代理和镜像服务都使用 `auto`，需要为两者分配不同的域名，并将各域名的 TLS-ALPN-01 验证请求转发到相应的监听端口。如需共用域名，可以手动配置证书。镜像服务和未启用网站的 HTTP 代理可以仅在外部终止 TLS。网站的 TLS 连接由 Retriever 处理。VLESS 则根据配置使用 TLS 或 REALITY。

镜像服务的公开地址必须采用规范形式，不含路径和末尾斜杠。建议使用独立域名，避免与其他应用共用域名或 Cookie。镜像服务默认要求密码。`reader` 和 `admin` 拥有相同的只读权限。支持 HTTP Basic 身份验证、Bearer 令牌和 Cargo 令牌。所有镜像用户都能访问全部已配置的来源，因此请勿接入私有仓库。

Retriever 不会将镜像密码转发给外部来源。启用身份验证后，返回给客户端的响应包含 `Cache-Control: private, no-store` 和 `Vary: Authorization`。请关闭镜像服务前端的共享 HTTP 缓存，并清除之前缓存的响应。Retriever 的内置缓存仍可正常使用。

只有镜像服务支持匿名读取选项。设置 `mirror.auth.enabled: false`、`RETR_MIRROR__AUTH__ENABLED=false` 或 `--no-auth` 中的任意一项即可启用。此时应在网络层限制镜像服务的访问范围。镜像服务拒绝向任意目标发起 CONNECT 的请求和所有写入操作。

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

OCI 缓存按摘要（digest）保存对象。对于同一仓库中的同一资源，使用不同 `Accept` 值的请求共用一条缓存记录。按标签请求清单或获取标签列表时会跳过缓存。

通过指定标签下载的 GitHub Releases 附件（`/releases/download/<tag>/`）可以缓存。通过 `/releases/latest/download/` 发出的请求始终会访问源站。对于 `mirror.sources.fixed` 中的文件，必须通过 `cache.ttl` 明确指定缓存有效期，或由源站通过 `max-age`、`s-maxage` 或 `Expires` 指定。所有情况都遵循通用缓存限制，包括不缓存带有 `Set-Cookie` 的响应。

对于大小未知的响应、部分响应、超过缓存容量上限的文件和可变索引，Retriever 直接流式传输，不写入磁盘。多个客户端同时请求同一缓存键时，后续请求最多等待 30 秒，让首个请求完成缓存写入。超时后，客户端可能各自下载该文件。缓存中仅保留一份副本。磁盘写入失败不会中断向客户端传输数据。

Retriever 最多同时改写两个请求的元数据。连接到源站前，Retriever 会等待最多 10 秒，以便获得处理资源。若此时仍有两个请求在处理中，则返回 HTTP 503。原始输入、解压后的响应和改写结果各自的大小上限都是 64 MiB。解析器的数据结构和网络缓冲区还会额外占用内存。

流式传输制品时，Retriever 最多等待 90 秒以接收来源的下一个数据块。等待客户端恢复读取的时间不计入超时。

命中缓存时，Retriever 会检查内部记录头和文件长度。如果条目缺失或损坏，Retriever 会释放其占用的空间，供重新下载时使用。写入 OCI 层时会校验 SHA-256，读取时不会对整个文件重新计算哈希。

缓存无法保证离线恢复。客户端仍可能需要最新的标签、索引或身份验证。
