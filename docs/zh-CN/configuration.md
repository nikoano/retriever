# 配置 Retriever

[English](../en/configuration.md) · [Русский](../configuration.md) · [简体中文](configuration.md)

[配置示例](../../examples/configs/README.zh-CN.md)为每种使用场景提供了完整的 YAML 文件和对应的环境变量列表。请在仓库根目录执行本指南中的命令。

## 命令

```sh
retriever licenses
retriever generate-config
retriever generate-schema
retriever uuid
retriever reality-keypair
retriever turn-keypair
retriever check --config examples/configs/socks.yaml
retriever run --config examples/configs/socks.yaml
retriever health --config examples/configs/socks.yaml
retriever doctor --config examples/configs/socks.yaml --url https://repo.maven.apache.org/maven2/
```

- `licenses` 输出可执行文件中包含的许可证声明。
- `generate-config` 输出运行本地 SOCKS5 代理所需的最小 YAML 配置。
- `generate-schema` 输出可供 YAML 编辑器使用的 [JSON Schema](#json-schema)。
- `uuid` 生成随机的第 4 版 UUID。`reality-keypair` 输出 [REALITY](vless.md) 的密钥对和短 ID。只有服务端需要私钥。
- `turn-keypair` 为 [TURN 隧道](#turnrelay)的一端生成一对 Ed25519 密钥。
- `check` 会检查配置、密钥文件、证书以及 SSH 主机密钥记录，检查范围包括 `management.agent.profiles` 中的试用配置。它还会检查 [SSH 远程端口转发](ssh.md#远程端口转发)的 `target` 格式，并拒绝空的 [GeoIP 下载目录](routing.md#geoip)路径。`type: direct` 和 `tls.mode: off` 不允许多余字段。检查期间不会建立网络连接。
- `run` 在同一个进程中启动所有已配置的服务。发送 SIGTERM 或按 Ctrl+C 可让进程[优雅关闭](#优雅关闭)。
- `tun` 连接 [Linux 上已有的 TUN 设备](tun.md)，使用所选入口的路由，不启动本地代理。
- `health` 检查配置的 TCP 地址是否有正在监听的套接字。需要与 `retriever run` 处于同一个 Linux 网络命名空间，并能访问 `/proc/self/net/tcp` 或 `/proc/self/net/tcp6`。检查不会建立客户端连接，也不会增加流量或错误计数。SmartDNS 的 DNS 应答和证书需要另行验证。若未启用本地机器人，且 Agent 已关闭或使用 `monitor` 角色，检查还覆盖[镜像源](sources.md)配置中的每个附加 `port`。如果其中任一端口没有正在监听的套接字，检查就会失败。使用 `host` 的源共用主端口。 对于 [TURN 入口](#turnrelay)，该命令通过 `/proc/self/net/udp` 和 `/proc/self/net/udp6` 检查 UDP 端口。
- 对于[远程端口转发](ssh.md#远程端口转发)，`health` 还会检查 SSH 会话以及所有远程端口的注册状态。即使没有本地监听端口也可以检查。请使用与服务相同的配置和 UID。
- 若启用了本地机器人或 Agent 权限高于 `monitor`，请使用启动配置和服务 UID 运行 `health`。命令通过本地管理套接字确认当前配置和远程端口转发是否就绪。临时服务可能使用不同端口，因此不会探测启动文件中的本地端口。
- `doctor` 通过每个出口发送 HTTPS HEAD 请求。默认地址为 `https://registry-1.docker.io/v2/`。Docker Hub 返回 401 表示服务可达，5xx 响应视为错误。可通过 `--url` 指定不含敏感信息的其他 HTTPS 地址。如果代理、镜像和 SmartDNS 共用某个出口，程序会按各自的 [DNS 策略](#dns)分别检测。报告显示出口名称以及每条路由中第一个可用的出口。任意检测失败时，即使备用出口可用，CLI 也会返回非零退出码。该命令不检查客户端发来的入站请求。

在主机上安装后，如果安装脚本成功创建了符号链接，就可以用短命令 `retr` 代替 `retriever`。详见[安装指南](install.md)。

## 配置方式

可通过 `-c`、`--config` 或环境变量 `RETR_CONFIG` 指定 YAML 文件路径。也可完全通过环境变量配置。通过 `listeners` 或各服务的顶层配置段启用入口。使用出口的路由需要显式指定 `upstreams` 列表。[`turnUdp` 和 `turnServer`](#turnrelay) 入口无需此列表。

### JSON Schema

不带参数运行 `generate-schema` 会将 JSON Schema（Draft 2020-12）写入标准输出。该命令不会读取配置或敏感信息。要把模式文件保存在 `config.yaml` 旁边，请在该文件所在目录执行以下命令。

```sh
retriever generate-schema > retriever.schema.json
```

在 VS Code 中安装 [YAML 扩展](https://marketplace.visualstudio.com/items?itemName=redhat.vscode-yaml) 后，将以下注释添加到 `config.yaml` 第一行。相对路径从 YAML 文件所在目录开始计算。

```yaml
# yaml-language-server: $schema=./retriever.schema.json
```

无论使用 `listeners`，还是使用 `socks`、`http`、`mirror` 等独立服务配置段，编辑器都能提供字段名和可选值提示。模式可检查类型和部分互斥设置。升级 Retriever 后请重新生成模式。启动服务前，在服务的工作目录中设置所需环境变量，再执行以下命令完成检查。此步骤还会检查密钥文件、TLS 设置和配置中的监听地址冲突。

```sh
retriever check -c config.yaml
```

### 环境变量和命令行

```sh
RETR_SOCKS__LISTEN=127.0.0.1:1080 \
RETR_UPSTREAMS='[{type: direct}]' \
retriever run
```

环境变量名中，双下划线分隔不同层级的字段，单下划线分隔驼峰式字段名中的单词。例如，`RETR_MIRROR__PUBLIC_URL` 对应 `mirror.publicUrl`。YAML 字符串支持用 `${NAME}` 引用环境变量。用于替换的变量名应避免使用 `RETR_` 前缀。如果引用的变量未设置，Retriever 会报错。

Retriever 先读取 YAML 文件并替换变量，再应用 `RETR_*` 环境变量，最后应用 `--set path=value` 和显式指定的命令行选项。覆盖数组时会替换整个数组。其他进程可能看到命令行参数，建议通过限制了访问权限的文件或环境变量传递密码。

单独设置的环境字段优先于整段设置。例如，`RETR_SOCKS__LISTEN` 会覆盖 `RETR_SOCKS` 中的地址。`RETR_*` 设置值必须使用 UTF-8。

解析完 `RETR_UPSTREAMS` 列表后，Retriever 会在 SSH 字段 `privateKeyContent`、`privateKeyPassphrase`、`knownHostsContent` 和 `serverHostKey` 中展开 `${NAME}`。在 `RETR_SERVER` 中，`hostKeyContent` 和 `authorizedKeysContent` 也支持这种写法。直接设置 `RETR_SERVER__HOST_KEY_CONTENT` 和 `RETR_SERVER__AUTHORIZED_KEYS_CONTENT` 时，Retriever 按原文读取并保留换行。详见 [SSH 密钥配置](ssh.md#在-yaml-和环境变量中配置密钥)。 解析 `RETR_LISTENERS` 列表后，`auth.password` 以及 SSH 服务端字段 `hostKeyContent` 和 `authorizedKeysContent` 也支持变量替换。

解析 `RETR_LISTENERS` 或 `RETR_UPSTREAMS` 列表后，Retriever 会展开整个 [`turnRelay`](#turnrelay) 配置块中的变量。`turnServer` 入口的 `privateKeyContent` 和 `publicKey` 字段也支持这种写法。请将[示例](../../examples/configs/README.zh-CN.md#turn)中的变量传给进程或容器。

对于 `RETR_MIRROR` 和 `RETR_MIRROR__SOURCES`，Retriever 先解析 YAML 再替换 `${NAME}`。通过 `RETR_LISTENERS` 配置镜像服务时，嵌套的 `sources` 也支持变量替换。还可以单独设置凭据。例如，`RETR_MIRROR__SOURCES__NPM__TEAM__AUTH__TOKEN` 对应 `mirror.sources.npm.team.auth.token`。[综合示例](../../examples/values.yaml)只需要为已启用的配置块设置环境变量。

### 通过 Telegram 临时配置

可以使用[机器人向导](telegram.md)中的按钮创建配置或导入 YAML。应用或回滚配置时，重启组以外的未更改路由会保留连接。配置发生变化的入口以及依赖已修改出口的入口会重启。修改[共用 TLS 端口](#共用-tls-端口)的任一入口时，整组入口都会重启。每次切换时都会更新管理端口。临时配置仅保存在内存中，恢复原配置或重启进程后失效。自定义网站目录中只应包含公开文件。

在私聊中使用 Doctor 检查草稿中的出口。每次应用前，机器人都会自动重新检查。在启动配置中通过 `telegram.doctorUrl` 和 `telegram.rollbackTimeout` 指定检查地址和可选的试用时长。默认值为 `https://registry-1.docker.io/v2/` 和 `5m`。取消计时器后，临时配置仅保留在内存中。

如果任一入口的路由中没有可用出口，机器人会阻止应用配置。如果部分检测失败，但每个入口仍有可用路由，则可确认切换。

可单独设置机器人的出口顺序，例如 `telegram.via: [fi, de]`。使用 `transport: upstreams` 且未指定 `via` 时，机器人会使用完整列表。`transport: direct` 不能和 `via` 组合使用。机器人保留启动时的 `telegram` 配置和通信路由，包括独立的管理 SSH 连接池。草稿中的路由故障不会使机器人失联。

单独确认后，可以导出完整的启动配置、临时配置或草稿 YAML。密码、令牌和内嵌密钥会以明文发送到 Telegram。文件路径仍保留为路径。

### 优雅关闭

收到 SIGTERM 或按下 Ctrl+C 后，Retriever 停止接收新连接，关闭空闲的 HTTP 长连接，并等待正在进行的传输完成，其中包括通过 SSH 通道的传输。默认最多等待 30 秒，超时后关闭剩余连接。再次发送 SIGTERM 或按 Ctrl+C 会立即结束等待。

可通过 YAML 顶层字段 `shutdownTimeout`、环境变量 `RETR_SHUTDOWN_TIMEOUT` 或 `run`、`check`、`health`、`doctor` 的 `--shutdown-timeout` 选项设置等待时间。默认值为 `30s`，设为 `0s` 可立即关闭。服务管理器或容器运行时在强制终止进程前应留出比该值更长的时间。

## 监听地址与出站连接

### 单个进程监听多个端口

在此示例中，1081 端口上的 SOCKS5 只使用 `de`，1082 端口上的 SOCKS5 只使用 `fi`。3128 端口上的 HTTP 首先使用 `de`，连接失败时再尝试 `fi`。每个命名的 SSH 出口都有自己的动态连接池。1081 上的 SOCKS5 和 3128 上的 HTTP 共用 `de` 连接池。如果 `de` 不可用，1081 端口不会切换到芬兰。

```yaml
upstreams:
  - {name: de, type: ssh, host: de.example.org, username: relay, privateKey: /run/keys/client, knownHosts: /run/keys/known_hosts}
  - {name: fi, type: ssh, host: fi.example.org, username: relay, privateKey: /run/keys/client, knownHosts: /run/keys/known_hosts}
listeners:
  - {name: socks-de, type: socks5, listen: '127.0.0.1:1081', via: [de]}
  - {name: socks-fi, type: socks5, listen: '127.0.0.1:1082', via: [fi]}
  - {name: http-auto, type: http, listen: '127.0.0.1:3128', via: [de, fi]}
dashboard:
  listen: 127.0.0.1:9091
metrics:
  listen: 127.0.0.1:9090
```

完整示例见[四台 SSH 服务器、故障切换和 Telegram](../../examples/configs/multi-ssh.yaml)及 [SOCKS5、HTTP、HTTPS 和 TCP 隧道](../../examples/configs/multi-mixed.yaml)。

- `listeners` 中的每一项都要设置 `name`、`type` 和入口参数。代理和隧道需要设置 `listen`。入口名称在所有入口中必须唯一，出口名称在所有出口中也必须唯一。名称由 1–64 个字符组成，可用 `A–Z`、`a–z`、`0–9`、`-`、`_` 和 `.`。未命名的出口使用从 1 开始的序号作为名称，例如 `via: ['1']`。
- 可设置多个 `socks5`、`http`、`mixed`、`https`、`telegramWeb`、`vless` 和 `tunnel` 入口。`https` 需要 TLS。每个进程最多配置一个 `mirror` 和一个 `smartDns`。`ssh` 入口启动 SSH 服务端，不能指定 `via`。反向转发在相应 SSH 出口的 `reverse` 中设置。
- `via` 按尝试顺序列出允许使用的出口。`listeners` 中的入口如果可以选择多个出口，就必须设置此字段。只有一个出口时可省略。空列表、未知名称以及重复的 `via` 项都会导致配置错误。只有选定的路由包含 `direct` 出口时才能直连。
- `listeners` 可与顶层 `socks`、`http`、`vless`、`mirror`、`smartDns`、`server` 和 `tunnels` 组合使用。不指定 `via` 时，需要出站连接的顶层配置段会按声明顺序使用整个出口列表。默认入口名称为配置段名称。隧道的默认名称依次为 `tunnel-1`、`tunnel-2` 等。

`type: mixed` 入口在同一个 TCP 端口上接受 SOCKS5 和 HTTP 连接。例如，下方的 7890 端口可使用 `socks5h://127.0.0.1:7890` 或 `http://127.0.0.1:7890`。客户端通过 HTTP CONNECT 访问 HTTPS 目标。两种协议共用 `via` 和 `auth`。监听非回环地址时必须设置 `auth.username` 和 `auth.password`。`udp: true` 仅为 SOCKS5 启用 UDP ASSOCIATE。此入口不支持到代理本身的 TLS 连接或 `site`。

```yaml
listeners:
  - {name: apps, type: mixed, listen: '127.0.0.1:7890', via: [local]}
upstreams:
  - {name: local, type: direct}
```

### 简写形式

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

`listen` 指定 IP 地址和端口。在回环地址上，未设置 `auth` 的 SOCKS5 入口允许免密访问。如需认证，请同时设置 `auth.username` 和 `auth.password`。在非回环地址上启用匿名 SOCKS5 时，必须明确设置 `auth: {enabled: false}`，并且不填写凭据。只应在可信网络中开放此端口，且应通过网络规则限制访问。SOCKS5 以明文传输用户名和密码。

SOCKS5 支持 TCP CONNECT 和可选的 [UDP ASSOCIATE](udp.md)。需在各个入口分别设置 `udp: true`。路由中必须包含 `direct` 出口或未设置 `httpsRelay` 的 `socks5` 出口。UDP 只会使用该路由中这两种类型的出口。HTTP 代理接受携带绝对 HTTP URL 的请求，并支持 CONNECT 隧道。HTTP 和 HTTPS 监听非回环地址时必须指定用户名和密码。

两种代理的客户端都能连接到所选出口可达的任意地址，因此只应允许受信任的客户端访问。普通 SOCKS5 和未加密的 HTTP 代理需要在网络层限制访问。任何能够访问本地 TCP 隧道监听端口的人都能连接到该隧道的固定目标。

`socks5`、`http`、`https` 类型的出口使用 `address` 指定地址，还可以配置 `auth`。使用 `https` 时，与 HTTP 代理之间的连接由 TLS 保护。`ssh` 类型的配置见 [SSH 指南](ssh.md)。如需允许直连，请显式添加 `type: direct`。

连接失败时，Retriever 会尝试当前路由的下一个出口。如果与 HTTP、HTTPS、SOCKS5 或 VLESS 代理本身的 TCP 连接失败，且路由中还有其他可选出口，Retriever 会在接下来的 5 秒内跳过这个代理。连接某个目标失败不会改变其他请求的出口顺序。SSH 连接池自行管理重连。

新请求到达时，Retriever 会重试。仓库返回 401 或 404 等状态码不会触发出口切换。已建立的数据流继续使用原出口。下载中断后，客户端需要重新发起请求。

### 共用 TLS 端口

[五个域名的示例](../../examples/configs/shared-sni.yaml)在同一进程中通过 `0.0.0.0:443` 提供两个 Telegram WEB 入口、一个 HTTPS 代理、镜像服务和 SmartDNS。也可使用[环境变量文件](../../examples/configs/shared-sni.env)。IP 地址和端口都相同时，Retriever 自动将入口组成一组。例如，`127.0.0.1:443` 与 `0.0.0.0:443` 存在监听冲突，无法组成一组。

客户端在 TLS ClientHello 中发送服务器名称（SNI）。同一监听地址上的每个域名只能对应一个入口。每个入口保留自己的 TLS、访问控制和 `via` 设置。

| 入口 | 域名来源 |
|---|---|
| [Telegram WEB](#telegram-web) | 每个 `telegramWeb` 入口的 `domain` |
| [HTTPS 代理](https.md) | 启用 TLS 的 `http` 或 `https` 入口的 `tls.domain`。共用端口时，`manual` 模式除 `cert` 和 `key` 外还需要这个字段 |
| [镜像服务](#镜像服务与-tls) | `mirror.publicUrl` 中 HTTPS 地址的主机名以及[镜像源](sources.md)的所有附加 `host` |
| [SmartDNS](smart-dns.md) | DoH 使用 `smartDns.domain`。示例中的 `smartDns.doh.listen` 和 `smartDns.sni.listen` 使用同一地址 |

访问 Telegram WEB、镜像服务、DoH 和 [HTTPS 代理提供的网页](https.md)时，HTTP 主机名（`Host` 或 `:authority`）必须与 SNI 一致，否则 Retriever 返回 HTTP 421。使用 CONNECT 或绝对 URL 进行代理转发时，目标主机名可以与代理主机名不同。

即使地址上只有一个入口，也会检查配置的域名。即使共用证书，停用其他入口后，剩余的 HTTPS 代理也不会接受已停用的域名。单独的 HTTPS 代理可使用手动 TLS 和包含 IP 地址的证书，省略 `tls.domain` 后通过 IP 连接。DoH 和 DoT 使用 `smartDns.domain`。HTTPS 镜像的 `publicUrl` 使用域名时，客户端应使用该域名或对应的附加 `host`。仓库专用端口使用镜像主域名。

域名精确匹配优先。在 `smartDns.sni.listen` 地址上，其他域名按 [SmartDNS 规则](routing.md)处理。只有客户端有权使用 SNI 代理且路由为 `proxy` 时才会转发。未设置规则时，未知域名将被拒绝。共用端口始终拒绝不带 SNI 的连接。

SmartDNS 为可选项。去掉示例中的 `smartDns` 后，其余四个域名仍可共用端口。DoT、普通 DNS、镜像源的附加端口以及其他服务需要独立的监听地址。更改组内任一入口或增减成员都会重启整组入口。如果同一个 SmartDNS 服务的 DoH 和 SNI 分别共用两个地址，这两个地址上的所有关联入口都会一起重启。

自动签发证书要求五个域名均指向服务器，公网 TCP 443 将 TLS 连接直接转交给 Retriever，中间设备不能终止 TLS。手动配置时，每个入口的证书需要覆盖该入口的所有域名。设置环境变量后可通过 `retriever check -c examples/configs/shared-sni.yaml` 验证配置。

### Telegram WEB

`telegramWeb` 入口通过 HTTPS 和 WebView 接受支持 [WEB v1](https://github.com/telegramdesktop/tproxy-server/blob/master/PROTOCOL.md) 的 Telegram 客户端。Retriever 从每个流的 MTProxy 头中读取数据中心编号，通过 `via` 指定的出口连接对应的数据中心。[SSH 示例](../../examples/configs/telegram-web.yaml)的出口只需允许 TCP 转发的 OpenSSH，无需单独部署 MTProxy、机器人或 SmartDNS。

在 Desktop 或终端向导 `retriever setup` 中，**Telegram WEB** 可设置公开网站、TLS、传输方式和限制。出口可选择直连、新建 SSH 或已有出口。新建 SSH 出口的队列允许 512 个请求，使用已有出口时保留原来的连接池设置。第一个密钥默认命名为 `main`，密钥值留空时自动生成。

终端中的 **Telegram WEB · доступы и QR-коды** 显示运行中进程的有效密钥，包括临时配置。草稿中的更改不会影响此列表。离线时可从草稿获取链接。如果检测到相同地址和域名的入口使用不同密钥列表，则禁止导出。Linux 仅允许同一网络命名空间中的进程所有者和 root 操作。Tab 切换全屏二维码，C 通过 OSC 52 请求复制到剪贴板，Enter 或 Esc 隐藏凭据。[机器人](telegram.md#telegram-web)也提供模板和连接链接。

`TG_WEB_DOMAIN` 是专用域名，不含协议和端口。公网 TCP 443 必须指向 TLS 监听地址，该地址可以与[其他入口共用](#共用-tls-端口)。`tls.mode: auto` 使用 `domain` 申请证书，手动模式需要 `cert` 和 `key`。普通请求由 `site` 处理。网站与 WEB 同源，`site.directory` 中只能放置可信文件。

每个入口必须提供非空的 `keys` 列表。每项的 `name` 为 1 至 48 个字符，`secret` 以 `dd` 开头，后接 32 位十六进制数字。名称与密钥值都必须唯一。入口级别的旧字段 `secret` 已不再接受。将原值移入列表即可保留旧链接。名称仅供管理员识别。持有链接 `tg://webproxy?server=<域名>&secret=<含 dd 的完整密钥>` 的人均可使用代理。链接、密钥以及带 `bridge` 参数的页面 URL 不应写入日志。

使用 [ENV 示例](../../examples/configs/telegram-web.env)时，密钥变量单独传给进程，与 `RETR_LISTENERS` 分开。示例假定已设置 `TG_WEB_DOMAIN`、`SSH_HOST`、`SSH_USER`、`SSH_KEY` 和 `SSH_KNOWN_HOSTS`。密钥只需生成一次并安全保存。十个链接需要十个名称与密钥各异的条目。重建服务器时，保持域名和密钥值不变即可继续使用原链接。

```sh
export TG_WEB_SECRET_1="dd$(openssl rand -hex 16)"
export TG_WEB_SECRET_2="dd$(openssl rand -hex 16)"
retriever check -c examples/configs/telegram-web.yaml
retriever run -c examples/configs/telegram-web.yaml
```

新增、改名或更换密钥可以通过配置直接应用，也可使用机器人和 Desktop 的临时 YAML，无需重启整个进程。变更会重启受影响的入口及其所在组。如需重启后保留，应写入主配置。

Desktop、终端和机器人可以禁用或重新启用密钥。禁用会立即关闭会话和流、中止未完成的请求读取并使令牌失效。同一实例内域名和密钥值相同的所有链接都会被禁用，更改 `listen`、改名或回滚临时配置后仍保持禁用。其他链接不受影响。**禁用状态仅保存在内存中**，直至再次启用密钥或重启 Retriever 实例。如需永久撤销，管理员须从主 YAML 中移除该项。移除最后一个密钥时，需要删除入口或换用新密钥。

每个密钥的统计信息包括 WEB 会话数、活动会话建立时的不同来源 IP 数量、双向流量字节数和上次使用时间。请求重试不会重复计入流量。进程重启后统计清零。

默认的 `carrier: https-lanes` 为每个流单独维护队列、序号和确认状态。文件传输重试时，另一个流仍可发送消息。该模式要求创建会话时使用 HTTP/2。使用 HTTP/1.1 或显式配置 `carrier: https` 时，所有流共用一个请求序列。模式在会话期间保持不变。

`limits` 的各字段均为正整数。括号内为默认值。

- `maxSessions`（16）限制每个入口的并发会话数。
- `maxPendingBootstraps`（128）限制已发放但尚未换取会话的令牌数量。令牌两分钟后过期。换取会话后，重试只能返回原来的有效会话。
- `maxStreams`（32，上限 128）限制每个会话的并发流数。
- `maxOpensPerSecond`（32）限制每个会话一秒内可打开的流数。

会话数达到上限后，服务器返回带 `Retry-After` 的 `503` 响应。流数达到上限时只关闭多余的流。队列还有会话级内存限制。为了同时打开 16 × 32 个通道，[示例](../../examples/configs/telegram-web.yaml)在 SSH 出口上设置了 `pool.maxQueue: 512`。SSH 默认值仍为 256。[本地测试](../../tests/load.zh-CN.md#telegram-web)验证重连和文件传输暂停时的短消息传输。

`site.theme` 可选择 `aggregates`、`timber`、`ceramics`、`native-plants` 或 `architectural-photo`。Linux 和 macOS 也可以使用 `site.directory` 指定网站目录。

两分钟内没有请求的会话会过期。内置数据中心 1–5 和 203 的地址。连接数据中心 1–5 的 IPv4 地址失败后，Retriever 会通过同一路由尝试 IPv6。未知数据中心只会关闭对应的流。客户端需要内置 WebView。暂不支持 Telegram Desktop 的外部浏览器备用模式、WSS、Middle Proxy 和通话所需的 UDP 转发。

### HTTPS 和 VLESS

[网站和 HTTPS 代理](https.md)可以共用一个端口。启用 `http.site` 需要配置 `http.auth`，并将 `http.tls.mode` 设为 `auto` 或 `manual`。浏览器可以通过 GET 和 HEAD 免密访问网站文件。转发请求和 CONNECT 仍需身份验证。

在 `http.site` 中选择以下一个字段，两者不能同时设置。

- `theme` 选择内置网站。可选值包括 `aggregates`、`timber`、`ceramics`、`native-plants` 和 `architectural-photo`。每个网站都有三种语言的页面。[ceramics 示例](../../examples/configs/proxy-theme.yaml)无需单独准备静态文件目录。
- Linux 和 macOS 上的 `directory` 指向包含 `index.html` 的独立公开目录。Windows 仅支持 `theme`。参见[自定义网站示例](../../examples/configs/proxy-site.yaml)。

[VLESS 服务器](vless.md)使用单独的 `vless.listen` 端口和保密的 `vless.uuid`。客户端上游设置 `type: vless`、格式为 `主机:端口` 的 `address` 以及相同的 `uuid`。支持通过 TCP 传输的 VLESS 0。暂不支持 UDP 和多路复用。

两端应选择相同的传输方式。使用 TLS 时，在服务端将 `vless.tls` 模式设为 `auto` 或 `manual`。使用 REALITY 时，在服务端配置 `vless.reality`，并在客户端上游同时配置 `reality` 和 `serverName`。两种传输方式均可在两端设置 `flow: xtls-rprx-vision` 来启用 Vision。关闭 Vision 时省略 `flow`。

使用常规 TLS 时，VLESS 客户端可通过 IP 连接，并按 `serverName` 指定的域名验证证书。对于 `https` 和基于 TLS 的 VLESS，可使用 `caFile` 指定受信任的 PEM 根证书。这些证书仅替代当前上游的内置根证书。服务器名称验证仍然启用。REALITY 不接受 `caFile`。

### httpsRelay

在俄罗斯采用 RKN/TSPU 白名单的网络中，能否连接 VPN 或 SSH 可能取决于 IP、TLS 服务器名称和协议。参阅 [Selectel 的分析](https://docs.selectel.ru/dedicated/troubleshooting/tspu/)。仅更改 DNS 无法访问被阻止的 IP。如果能访问自己的可信 HTTPS 代理，它可以接受 CONNECT 请求并建立到主服务器的 TCP 连接。

只在需要的出口中添加 `httpsRelay`。省略该块时，路由保持不变。第一台服务器可运行 Retriever，使用[现有证书](../../examples/configs/proxy-tls.yaml)或 [ACME](../../examples/configs/proxy-acme.yaml)。限制访问权限并允许 CONNECT 连接所需端口。最终 VPS 只需启用 TCP 转发的 OpenSSH。如果运营商不允许连接第一台服务器，此方法无效。Retriever 不会搜索可访问的服务器，也不会冒用其他域名。

```yaml
listeners:
  - {name: apps, type: mixed, listen: '127.0.0.1:7890', via: [vps]}
upstreams:
  - name: vps
    type: ssh
    host: ssh.example.org
    username: user
    privateKey: /run/keys/client
    knownHosts: /run/keys/known_hosts
    httpsRelay:
      address: edge.example.org:443
      ip: 192.0.2.61
      auth: {username: proxy, password: '${HTTPS_RELAY_PASSWORD}'}
```

- 请替换示例地址。必填字段 `address` 使用 `主机:端口`。可选的 `ip` 可固定第一台服务器的 IP，省去 DNS 查询。此时应在 `address` 中填写该服务器的真实 DNS 名称，以便 Retriever 校验证书。可选的 `caFile` 指定 PEM 根证书，仅替换第一台服务器的内置根证书。
- 第一台服务器使用独立的 `auth`，包含 `username` 和 `password`。在 `RETR_UPSTREAMS` 中，`httpsRelay.auth.password` 的变量在列表解析后展开。使用 [.env 文件](../../examples/configs/ssh-https-relay.env)时，还需将 `HTTPS_RELAY_PASSWORD` 传给进程或容器。
- 第一台服务器接收最终服务器的主机名和端口并解析该域名。SSH 仍验证最终服务器的主机密钥，HTTPS 和 VLESS TLS 仍验证最终服务器的证书。普通 HTTP 和 SOCKS5 的凭据对第一台服务器可见。
- 支持 `ssh`（含反向转发）、`http`、`https`、TCP 模式的 `socks5` 和未启用 Vision 的 TLS `vless`。不能与 `direct`、`flow` 或 `reality` 共用。CONNECT 不传输 UDP ASSOCIATE 或 QUIC。隧道内的 DNS 仍可使用 DoH。
- 失败时该出口不会绕过中继直连服务器。仍会按 `via` 尝试其他出口。若必须通过中继，请仅列出配置了 `httpsRelay` 的出口。VPN 固定第一台服务器的地址。链接和二维码包含密码，导入时会显示两台服务器的地址。设置了 `caFile` 的连接无法分享。

请先验证配置，再测试经过两台服务器的完整路径。执行以下命令前请设置[示例](../../examples/configs/ssh-https-relay.yaml)中的变量。

```sh
retriever check -c examples/configs/ssh-https-relay.yaml
retriever doctor -c examples/configs/ssh-https-relay.yaml
```

### turnRelay

要转发流量，需要两个 Retriever 实例和一台允许向 VPS 转发 UDP 的独立 [TURN 服务器](https://www.rfc-editor.org/rfc/rfc8656.html)。VPS 上的 `turnServer` 接收端始终连接到其配置中的 `target`。在客户端上，要转发 TCP，请将 `turnRelay` 添加到出口。要将 UDP 转发给一个固定服务，请将其添加到 `turnUdp` 入口。`turnServer` 和 `turnUdp` 入口都通过 `listeners` 配置，不能指定 `via`。

#### 密钥与固定地址 UDP 转发

1. 在 VPS 和客户端上分别运行 `retriever turn-keypair`。命令以无填充的 base64url 格式输出 `TURN_PRIVATE_KEY`（PKCS#8）和 `TURN_PUBLIC_KEY`（SPKI）。将各自的私钥保留在生成密钥的主机上。交换公钥后，通过可信渠道核对。双方在 QUIC 的 TLS 1.3 握手过程中验证对方的公钥。
2. 在 VPS 上设置 [turn-server.yaml](../../examples/configs/turn-server.yaml) 所需的环境变量。将 `TURN_SERVER_PRIVATE_KEY` 设为本机私钥，`TURN_CLIENT_PUBLIC_KEY` 设为客户端公钥。`turnServer` 入口在 UDP 端口 56000 接收来自 TURN 服务器的流量。使用 `protocol: udp` 时，将 `target` 设为 UDP 服务的 IP 和端口，示例中为 `127.0.0.1:51820`。客户端无法更改目标。

```sh
retriever check -c examples/configs/turn-server.yaml
retriever run -c examples/configs/turn-server.yaml
```

3. 在客户端设置 [turn-udp.yaml](../../examples/configs/turn-udp.yaml) 所需的环境变量。用 `TURN_CLIENT_PRIVATE_KEY` 向 `privateKeyContent` 传入客户端私钥，用 `TURN_SERVER_PUBLIC_KEY` 向 `publicKey` 传入 VPS 公钥。在 `turnRelay` 中填写 TURN 服务器的 `address`（`TURN_ADDRESS`，如 `turn.example.org:3478`）、`auth.username` 和 `auth.password`（`TURN_USERNAME` 和 `TURN_PASSWORD`）。将 `peer` 设为 TURN 服务器可访问的 VPS 接收端 IP 和 UDP 端口（`TURN_PEER`，如 `192.0.2.10:56000`）。

```sh
retriever check -c examples/configs/turn-udp.yaml
retriever doctor -c examples/configs/turn-udp.yaml
retriever run -c examples/configs/turn-udp.yaml
```

让应用向 `127.0.0.1:9000` 发送数据报。`turnUdp` 入口仅监听回环地址，最多跟踪 32 个来源 IP 和端口组合，空闲 60 秒后释放对应条目。Retriever 支持最大为 65,507 字节的 UDP 数据报，按每片最多 1,100 字节拆分后通过 QUIC DATAGRAM 传输。每个发送方最多同时重组 16 个数据报。超过 2 秒仍不完整的数据报会被丢弃。要测试完整路径，请向 UDP 服务发送请求并检查响应。

- `transport` 指定从客户端到 TURN 服务器的连接方式，可选 `udp`（默认）、`tcp` 或 `tls`。从 TURN 服务器到 VPS 始终使用 UDP。如果 `address` 中是 DNS 名称，可设置 `ip` 跳过 DNS 查询。使用 `tls` 时，证书仍按 `address` 中的名称验证。只有此模式允许使用 `caFile` 指定 TURN 服务器的可信 PEM 根证书。
- 在 Linux 上，`health` 通过 `/proc` 检查各入口的本地 UDP 端口。对于 `turnUdp`，`doctor` 经 TURN 连接 VPS 上的 Retriever 并等待确认，期间不会向 `target` 发送数据报。只有 `turnServer` 且未配置出口时不适用 `doctor`。

#### 通过 TURN 使用 SSH 和其他出口

OpenSSH 使用相同的隧道密钥和 TURN 设置。在 VPS 上，[turn-server-tcp.yaml](../../examples/configs/turn-server-tcp.yaml) 中的接收端监听 UDP 端口 56000，通过 `protocol: tcp` 和 `target: 127.0.0.1:22` 连接到本地 SSH 服务器。

```sh
retriever check -c examples/configs/turn-server-tcp.yaml
retriever run -c examples/configs/turn-server-tcp.yaml
```

在客户端为 [turn-ssh.yaml](../../examples/configs/turn-ssh.yaml) 设置 [SSH 和 TURN 环境变量](../../examples/configs/README.zh-CN.md#turn)。应用可通过 SOCKS5 或 HTTP 连接到 `127.0.0.1:7890`。SSH 连接池和[远程端口转发](ssh.md#远程端口转发)也通过该隧道工作。`doctor` 会检查经 SSH 到 HTTPS 测试地址的完整路径。

```sh
retriever check -c examples/configs/turn-ssh.yaml
retriever doctor -c examples/configs/turn-ssh.yaml
retriever run -c examples/configs/turn-ssh.yaml
```

- `turnRelay` 支持 `ssh`、`http`、`https`、`socks5` 和基于 TLS 的 `vless`，不能与 `direct`、`httpsRelay`、`flow` 或 `reality` 同时使用。如果 TURN 不可用，该出口不会改为直连。要确保整条路由经过 TURN，请在 `via` 中只列出配置了 `turnRelay` 的出口。
- TURN 服务器接收的是接收端的 `peer` 地址。出口地址（SSH 的 `host` 和 `port` 或代理的 `address`）不会被发送给 TURN 服务器用于路由。Retriever 仍会根据主机名和端口核对 SSH 密钥，或根据服务器名称验证 TLS 证书。接收端可以读取未加密的 HTTP 和 SOCKS5 流量。
- 每个 QUIC 连接最多承载 128 条 TCP 流。连续 60 秒没有打开的流时，连接会关闭。要使用 [SOCKS5 UDP ASSOCIATE](udp.md#turnrelay)，请在接收端设置 `protocol: socks5`，并将 `target` 设为 SOCKS5 代理地址。

<a id="turnrelaycredentials"></a>

#### turnRelay.meetingLink

**`check` 在本地验证邀请链接格式。** 缺少适配器时会向 `stderr` 输出警告。退出码 0 表示配置有效。 当前的 CLI 尚未提供获准访问 VK 通话或 Yandex Telemost 的 TURN 服务器的适配器。即使只有备用出口使用邀请链接，`run` 和 `doctor` 也会拒绝该配置。要使用可连接的路由，请通过 `address` 和 `auth` 配置[自己的 TURN 服务器](#turnrelay)。

在 [SSH 示例](../../examples/configs/turn-meeting.yaml)中，将 `TURN_MEETING_LINK` 设为自己的会议链接，不要包含查询参数或片段。链接必须与指定的 `provider` 匹配。

| `provider` | `meetingLink` 格式 |
|---|---|
| `vk` | `https://vk.com/call/join/<id>` 或 `https://vk.ru/call/join/<id>` |
| `telemost` | `https://telemost.yandex.ru/j/<id>` 或 `https://telemost.yandex.com/j/<id>` |

链接长度不能超过 2,048 字节。`<id>` 只能包含 ASCII 字母、数字、连字符和下划线。在此模式下，`turnRelay` 只能包含以下五个必填字段。

```yaml
turnRelay:
  provider: vk
  meetingLink: '${TURN_MEETING_LINK}'
  peer: ${TURN_PEER}
  privateKeyContent: ${TURN_CLIENT_PRIVATE_KEY}
  publicKey: ${TURN_SERVER_PUBLIC_KEY}
```

```sh
retriever check -c examples/configs/turn-meeting.yaml
```

邀请链接不能与 `address`、`ip`、`transport`、`auth` 或 `caFile` 同时使用。请妥善保管链接和私钥。

如果 0.27–0.29 版配置中包含 `credentials`，请将此配置块替换为 `auth`，并填写自有 TURN 服务器的用户名和密码。

## Retriever 更新

`updates.enabled` 默认为 `true`，控制后台检查。关闭后仍可手动检查。默认来源是 GitHub Releases。使用其他 Retriever 镜像时，`mirror` 为 HTTPS 根地址，例如 `https://mirror.example.org`。URL 不能包含凭据、查询参数或片段。私有镜像可用 `auth` 配置凭据。

`transport: auto` 按声明顺序使用出口，未配置出口时直连。`upstreams` 要求至少有一个出口。`via` 限制可用出口并指定顺序。除非选中了 `type: direct`，所有出口失败时不会回退到直连。`transport: direct` 不允许 `via`。示例假定已配置 `fi` 和 `de`。

```yaml
updates:
  enabled: true
  transport: auto
  via: [fi, de]
  mirror: https://mirror.example.org
  auth: {username: reader, password: "${MIRROR_PASSWORD}"}
```

```sh
RETR_UPDATES__ENABLED=true
RETR_UPDATES__TRANSPORT=auto
RETR_UPDATES__VIA='[fi, de]'
RETR_UPDATES__MIRROR=https://mirror.example.org
RETR_UPDATES__AUTH__USERNAME=reader
RETR_UPDATES__AUTH__PASSWORD="${MIRROR_PASSWORD}"
```

镜像从 `/nikoano/retriever/releases/latest/download/latest.txt` 提供标签，文件取自指定版本的 `/nikoano/retriever/releases/download/vX.Y.Z/`。缺少 `latest.txt` 的发行版无法通过这种方式发现。镜像失败时不会改用 GitHub。Cosign 可能需要通过同一路由访问 Sigstore。详见[安装说明](install.md)。

## DNS

顶层 `dns` 配置段控制出站连接的域名解析。要接收设备发来的 DNS 查询，请单独配置 [SmartDNS](smart-dns.md)。

| 使用场景 | `mode: auto`（默认） |
| --- | --- |
| 镜像服务通过 `direct` 直连 | 系统 DNS |
| 未设置 `allowedIps` 的镜像源通过 SSH、SOCKS5、HTTP、HTTPS 或 VLESS 出站 | 通过选定的出口使用 DNS over HTTPS（DoH） |
| 镜像源的 `allowedIps` 非空 | 所有出口均使用系统 DNS |
| 普通代理和本地 TCP 端口转发 | `direct` 使用系统 DNS。其他出口将目标主机名交给远端解析。 |
| SmartDNS | 通过 DoH 转发 DNS 查询并解析 SNI 代理的目标主机名 |

`doh` 模式强制所有出口使用 DoH，包括 `direct`。`system` 模式使用系统 DNS，并将目标 IP 传给上游。这些设置也适用于 SOCKS5 UDP 中的域名。若首台服务器仅配置主机名且未固定 IP，任何模式下连接它都需要系统 DNS。使用 `httpsRelay` 时，首台服务器为 HTTPS 代理。使用 `turnRelay` 时，首台服务器为 TURN 服务器。

遇到 `SERVFAIL` 时，Retriever 会为当前查询尝试下一个解析器。`NXDOMAIN` 会终止查询。并行查询 A 和 AAAA 时，只要其中一个地址族返回可用地址即可。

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

默认情况下，镜像服务和 SNI 代理仅连接已验证的公网 IP，连接前不会再次解析域名。镜像服务请求上游或跟随允许的重定向时，会在 TLS 和 `Host` 请求头中使用对应 URL 的主机名。

要访问内网[独立源](sources.md)，可配置 `allowedIps`，例如 `[10.0.0.8/32, 10.0.0.9/32]`。非空列表会替换该源默认允许的地址范围。**所有**解析出的地址（包括公网 IP）都必须位于指定网段内，申请令牌和传输文件时也遵循此规则。只要有一个地址超出范围，Retriever 就会拒绝连接。使用 `auto` 模式时，非空列表要求系统 DNS 能够解析相应的内部域名。明确指定的 `doh` 和 `system` 模式仍然有效。

## 监控

指标监听端口默认关闭。可通过 `--metrics-listen 127.0.0.1:9090`、`metrics.listen` 或 `RETR_METRICS__LISTEN` 启用独立端口上的 [Prometheus 指标接口](metrics.md)，路径为 `/metrics`。监听非回环地址时，必须指定 `metrics.auth.username` 和 `metrics.auth.password`。`metrics.tls` 的配置方式与 HTTP 代理相同。每个启用自动 TLS 的监听端口都需要独立的域名。

[统计面板](dashboard.md)使用单独的端口。可通过 `dashboard.listen`、`RETR_DASHBOARD__LISTEN` 或 `--dashboard-listen 127.0.0.1:9091` 设置。浏览器页面位于 `/stats`，数据快照位于 `/stats.json`。面板有自己的 `auth` 和 `tls` 设置。如果未指定用户名和密码，能访问该端口的任何人都可以读取统计信息。启用 Hub 后，面板监听非回环地址时必须设置 `dashboard.auth.password`。只设置 `password` 时，任意用户名配合正确的密码都能通过认证。只设置 `username` 时，必须使用指定用户名和空密码。建议设置密码并配置 TLS 或在网络层限制访问。

在 Telegram 中，点击 **Статистика**（统计）查看汇总信息，或点击 **Выходы**（出口）查看出口状态。使用机器人或面板不会自动启用 `/metrics`。

### 多实例监控与管理

可在 `management` 中单独或同时启用 [Hub 和 Agent](management.md)。两者默认均关闭。Hub 网页面板保持只读。若 Agent 已授权，管理员可以在 [Hub 的 Telegram 机器人](telegram.md)中点击 **Экземпляры**（实例），然后选择客户端。即使 Hub 不可达，其他服务仍会继续运行。

- `hub.listen` 指定用于接收报告和轮询任务的端口。监听非回环地址时需要配置 `hub.tls`。`hub.clients` 可配置 1–256 个 Agent，每个 Agent 的 `name` 和 `token` 都必须唯一。
- `agent.url` 是不含路径的 HTTPS 地址，例如 `https://hub.example.org:9200`。`agent.token` 应填写 `hub.clients` 中对应的令牌。使用私有 CA 时，可在 `agent.caFile` 中指定其 PEM 文件路径。`agent.via` 设置出口的使用顺序。直连需要配置 `type: direct` 出口。
- `agent.interval` 和 `agent.idleInterval` 默认分别为 `1m` 和 `10m`。请设置 `1s` 到 `24h` 之间的整数秒。空闲时的间隔不能短于常规间隔。
- 默认的 `agent.wakeSsh: true` 允许为上报和轮询任务新建 SSH 连接。若要节省流量，可设为 `false`。此时通过 SSH 进行后台通信需要使用现有连接中的空闲通道。开始试用配置时，显式执行的 Hub 连通性检查可能会打开新会话。
- 在客户端通过 `agent.role` 设置权限。默认角色 `monitor` 仅允许查看统计信息。`diagnostics` 还允许执行 Doctor 和域名路由检查，`control` 进一步允许重新连接 SSH 和启停入口，`admin` 还允许试用、确认和回滚预设配置。
- 可以省略 `agent.allowControl`。若指定此字段，`monitor` 必须使用 `false`，其他角色必须使用 `true`。将此字段设置为 `true` 但未显式指定角色时，配置检查会失败。
- `agent.pollInterval` 指定 Agent 从 Hub 轮询任务的间隔，默认为 `15s`。可设置为 `2s` 到 `60s` 之间的整数秒。`monitor` 不轮询任务。统计上报频率由其他字段单独控制。
- `admin` 可以在 `agent.profiles` 中设置最多 64 个配置。键为由 1–32 个 ASCII 字母、数字或 `-`、`_`、`.` 组成的名称。值为完整的嵌套服务 YAML 配置，不含 `management` 或 `telegram`。每份配置都须包含 `agent.via` 所需的出口。Hub 按名称选择配置，具体内容保留在客户端。
- `agent.rollbackTimeout` 指定开始试用后的确认时限，默认为 `5m`。可设置为 `30s` 到 `1h` 之间的整数秒，并且至少为 `pollInterval` 的三倍。未确认时，Agent 会自行恢复之前的配置。确认后，更改保留在内存中，直至重启或手动恢复。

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
- `off` 是默认模式，适用于没有独立源的共享镜像服务。如果由外部服务器终止 TLS，请将 `publicUrl` 设为对外提供服务的 HTTPS 地址，并限制对内部端口的访问。

从 0.1.1 起，`auto` 模式下新签发的证书使用 ECDSA P-256 密钥。证书有效期过了三分之二时，Retriever 开始续期。从 0.1.0 升级时，请保留 `tls.directory` 指定的 ACME 目录及其内容。Retriever 会读取已有的 P-384 证书和 ACME 账户密钥。续期后，Retriever 使用新的证书文件。包含旧私钥的原文件仍保留在同一目录下。

`http` 监听端口也支持相同的 `tls` 配置。如果 HTTP 代理和镜像服务都使用 `auto`，需要为两者分配不同的域名，并将各域名的 TLS-ALPN-01 验证请求转发到相应的监听端口。即使手动配置证书，[共用 TLS 端口](#共用-tls-端口)的入口也必须使用不同域名。没有独立源的共享镜像服务和未启用网站的 HTTP 代理可以仅在外部终止 TLS。网站的 TLS 连接由 Retriever 处理。VLESS 则根据配置使用 TLS 或 REALITY。

请将 `mirror.publicUrl` 设为规范地址，包含协议，不含路径和末尾斜杠。建议使用独立域名，避免与其他应用共用域名或 Cookie。共享地址仅供读取，默认要求提供密码。`reader` 和 `admin` 拥有相同权限。支持 HTTP Basic 身份验证、Bearer 令牌和 Cargo 令牌。

`--no-auth` 关闭镜像服务的密码检查，也适用于 `listeners` 中定义的镜像服务。顶层镜像服务还可使用 `mirror.auth.enabled: false` 或 `RETR_MIRROR__AUTH__ENABLED=false`。在 `listeners` 中可以为镜像服务设置 `auth: {enabled: false}`。此时应在网络层限制访问范围。镜像服务拒绝向任意目标发起 CONNECT 的请求。

### 独立源

在 `mirror.sources.<格式>.<名称>` 下配置[私有仓库与发布](sources.md)。每个配置对象需指定 HTTPS 基础地址 `url`，并选择以下两个字段之一。额外入口沿用主镜像的 `via` 路由。

- `host` 指定主端口上的完整域名。需设置 `mirror.tls.mode: manual`，并提供覆盖镜像主域名及所有附加域名的证书。
- `port` 在 `mirror.listen` 指定的 IP 上开放另一个端口。客户端使用 `mirror.publicUrl` 的主机名。所有独立源都使用端口时，可选择 `auto` 或 `manual`。

独立源要求 `mirror.publicUrl` 使用 HTTPS，并在 Retriever 本身启用 TLS。可选字段 `ca` 指定 PEM 格式的根证书文件。设置后，该源的出站连接仅信任此文件中的根证书，仍会验证主机名。

| `auth.mode` | 客户端权限由谁检查 | Retriever 如何访问源 |
|---|---|---|
| `anonymous`（默认） | Retriever 根据 `mirror.auth` 检查 | 不发送上游凭据 |
| `service` | Retriever，必须提供镜像服务密码 | 使用 `auth.username` 和 `auth.password`，或 `auth.token`（Bearer） |
| `passthrough` | 由上游仓库检查，跳过镜像服务密码检查 | 转发客户端提供的凭据（如有） |

使用 `service` 时，所有持有镜像服务密码的用户都可以使用服务账户的权限读取数据。使用 `passthrough` 时，请在客户端配置自己的仓库凭据。如果上游允许匿名读取，通过此入口也能匿名读取。发布要求使用 `passthrough`、设置 `push: true`、采用受支持的格式并拥有上游写入权限。发布默认关闭。禁止 HTTP DELETE。

独立源的响应以及已开启身份验证的共享镜像服务响应都包含 `Cache-Control: private, no-store` 和 `Vary: Authorization`。请关闭镜像服务前端的共享 HTTP 缓存，并清除之前缓存的响应。

### 本地测试 ACME

测试要求 `PATH` 中有 `openssl`、`curl` 和 [Pebble 2.10.3](https://github.com/letsencrypt/pebble/releases/tag/v2.10.3) 可执行文件。在项目根目录运行即可，无需 root 权限。

```sh
cargo test --locked --lib proxy::acme_test::issue_restart_renew -- --ignored --nocapture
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

通过共享镜像地址下载的文件共用磁盘缓存。配置独立 `host` 或 `port` 的镜像源在任何 `auth.mode` 下都会绕过该缓存。以下规则适用于共享地址。容量上限按文件逻辑大小计算，包括数据、元数据和为正在下载的文件预留的空间。还需为文件系统开销和仍处于打开状态的文件留出磁盘空间。缓存写满时，Retriever 优先淘汰最久未使用的条目。TTL 从写入完成时开始计算。来源返回的 `Cache-Control` 和 `Expires` 响应头可以缩短保留时间。

OCI 缓存按摘要（digest）保存对象。对于同一仓库中的同一资源，使用不同 `Accept` 值的请求共用一条缓存记录。按标签请求清单或获取标签列表时会跳过缓存。

通过指定标签下载的 GitHub Releases 附件（`/releases/download/<tag>/`）可以缓存。通过 `/releases/latest/download/` 发出的请求始终会访问源站。对于通过 URL 字符串配置的 `mirror.sources.fixed` 中的文件，必须通过 `cache.ttl` 明确指定缓存有效期，或由源站通过 `max-age`、`s-maxage` 或 `Expires` 指定。所有情况都遵循通用缓存限制，包括不缓存带有 `Set-Cookie` 的响应。

对于大小未知的响应、部分响应、超过缓存容量上限的文件和可变索引，Retriever 直接流式传输，不写入磁盘。多个客户端同时请求同一缓存键时，后续请求最多等待 30 秒，让首个请求完成缓存写入。超时后，客户端可能各自下载该文件。缓存中仅保留一份副本。磁盘写入失败不会中断向客户端传输数据。

Retriever 最多同时改写两个请求的元数据。连接到源站前，Retriever 会等待最多 10 秒，以便获得处理资源。若此时仍有两个请求在处理中，则返回 HTTP 503。原始输入、解压后的响应和改写结果各自的大小上限都是 64 MiB。解析器的数据结构和网络缓冲区还会额外占用内存。

流式传输制品时，Retriever 最多等待 90 秒以接收来源的下一个数据块。等待客户端恢复读取的时间不计入超时。

命中缓存时，Retriever 会检查内部记录头和文件长度。如果条目缺失或损坏，Retriever 会释放其占用的空间，供重新下载时使用。写入 OCI 层时会校验 SHA-256，读取时不会对整个文件重新计算哈希。

缓存无法保证离线恢复。客户端仍可能需要最新的标签、索引或身份验证。
