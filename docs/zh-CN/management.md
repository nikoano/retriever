# 监控多个实例

[English](../en/management.md) · [Русский](../management.md) · [简体中文](management.md)

一个 **Hub** 可以接收多个 **Agent** 的报告。在 Hub 上使用[一个 Telegram 机器人](telegram.md)或[统计面板](dashboard.md)即可查看。每个客户端保留自己的配置。即使 Hub 不可用，客户端也会继续提供本地服务。两个角色默认均关闭。

## 中央服务器

示例在 9200 端口启动 HTTPS Hub，在 9091 端口启动本地面板，并启用直连的机器人。只需一个界面时，可删除另一个配置段。[management-hub.yaml](../../examples/configs/management-hub.yaml) 和 [ENV 示例](../../examples/configs/management-hub.env) 均使用已签发的 Hub 域名证书。自动签发请参阅 [ACME 要求](configuration.md)。

```yaml
management:
  hub:
    listen: 0.0.0.0:9200
    tls:
      mode: manual
      cert: ${TLS_CERT}
      key: ${TLS_KEY}
    clients:
      - name: desktop
        token: ${DESKTOP_TOKEN}
      - name: branch
        token: ${BRANCH_TOKEN}
dashboard:
  listen: 127.0.0.1:9091
  auth:
    username: monitor
    password: ${DASHBOARD_PASSWORD}
telegram:
  token: ${TELEGRAM_TOKEN}
  admins: ['${TELEGRAM_ADMIN_ID}']
  transport: direct
  notifications: true
```

1. 每个 Agent 配置一条记录，支持 1–256 个客户端。名称为 1–32 个 ASCII 字母、数字或 `-`、`_`、`.`，忽略大小写后必须唯一。保留名称为 `local`、`.` 和 `..`。
2. 为每个客户端生成不同的随机令牌，例如执行 `openssl rand -hex 32`。令牌长度为 16–256 个字符，允许 `A–Z a–z 0–9 - . _ ~ + / =`。每个客户端只应获得自己的令牌。请勿与面板密码或机器人令牌混用。
3. 用 `TLS_CERT` 和 `TLS_KEY` 指定证书和密钥文件。Hub 监听非回环地址时必须启用 TLS。如果由同机的其他进程终止 TLS，可以在 `127.0.0.1:9200` 上监听 HTTP，转发 `/v1/report` 请求并保留 `Authorization` 请求头。Agent 始终使用 HTTPS。
4. 限制报告接收端口的访问范围。统计面板使用单独的端口。启用 Hub 后，面板监听非回环地址时必须设置密码。通过网络传输密码时请使用 HTTPS。

## 桌面端服务目录

Hub 可以发布镜像和代理地址，工作站无需运行 Agent。[YAML 示例](../../examples/configs/management-catalog.yaml)和[环境变量示例](../../examples/configs/management-catalog.env)在 `LAN_IP` 的 3128（HTTP）、1080（SOCKS5）和 9200（Hub TLS）端口监听。两个代理使用 `UPSTREAM_ADDRESS`。外部镜像已在 `MIRROR_URL` 运行。普通 HTTP 和 SOCKS5 代理以明文传输密码，请仅在可信网络中使用。

1. 在 `management.hub.services` 中添加最多 128 个条目。每个条目包含 `name`、`type` 和 `url`。名称含 1–64 个 ASCII 字母、数字或 `-`、`_`、`.`，忽略大小写后必须唯一。`mirror` 支持 HTTP 和 HTTPS，`proxy` 还支持显式指定端口的 SOCKS5 和 SOCKS5H。请填写客户端可访问的地址，不含路径、凭据、参数和片段。实际服务需要另行配置。
2. 在 `management.hub.readers` 中添加最多 256 个条目。每项需要 1–32 个字符的名称、独立的随机 `token` 和明确列出服务名称的 `services` 列表。令牌格式与 Agent 相同，同一 Hub 上两类令牌不能重复。示例中的 `CATALOG_TOKEN` 可读取三个地址，`GUEST_TOKEN` 只能读取镜像。Hub 至少需要一个读取者或 Agent。
3. 检查配置并启动 Hub。在工作站打开[开发工具 → Hub](../../desktop/README.zh-CN.md#hub-目录)，输入 HTTPS 地址（例如 `https://hub.example.org:9200`）和读取令牌。证书必须匹配主机名或 IP。在工具表单中单独输入服务密码。工具直接连接所选地址。
4. 更改地址时保留服务名称，更新 `url` 并应用 Hub 配置。要撤销权限，可以轮换令牌、删除读取者或缩小其授权列表。客户端刷新后可查看变化。撤销目录访问不会撤销服务密码或删除已配置的地址。

桌面端使用 `Authorization: Bearer` 请求 `GET /v1/services`。外部代理终止 TLS 时，请转发此路径和请求头，禁用缓存。响应仅包含该令牌可查看的名称、类型和地址组成的 `services` 数组。空授权列表返回空数组。令牌无效时返回 401，未配置读取者时返回 404。目录令牌无权上报数据或领取任务。

## 客户端

在 [Android](../../android/README.zh-CN.md) 和 [iOS](../../ios/README.zh-CN.md) 配置设置中输入 Hub 的 HTTPS 地址和单独的设备令牌。清空两个字段即可停用。VPN 和本地代理模式都使用 `monitor` 角色，通过所选上游发送报告。导入 YAML、链接或二维码不会授予 Hub 访问权限。Desktop 在 VPN 模式下不启动 Agent。

将 `HUB_URL=https://hub.example.org:9200` 替换为自己的 Hub 地址，使用 `desktop` 记录中的 `DESKTOP_TOKEN`。URL 不应包含路径、参数或凭据。使用私有 CA 时可通过 `management.agent.caFile` 指定 PEM 文件来替换内置根证书。仍会验证服务器名称。

```yaml
socks:
  listen: 127.0.0.1:1080
upstreams:
  - name: local
    type: direct
management:
  agent:
    url: ${HUB_URL}
    token: ${DESKTOP_TOKEN}
    via: [local]
    interval: 1m
    idleInterval: 10m
    allowControl: false
```

[YAML 示例](../../examples/configs/management-agent.yaml)和 [ENV 示例](../../examples/configs/management-agent.env)在本地启动 SOCKS5 并直接上报。如需复用现有配置，只需添加 `management.agent`，并在 `via` 中指定已有出口的名称。省略 `via` 时按声明顺序尝试全部已配置出口。至少需要一个出口。客户端无需为上报开放入站端口。

通过桌面向导或 `retr setup` 添加出口时，Agent 的原路由保持不变。如果未设置 `management.agent.via`，向导会按原顺序填入已有出口的名称。已明确指定的列表保持不变。

在项目根目录中使用各示例所需的环境变量检查配置。在服务器和客户端上分别将对应命令中的 `check` 换为 `run` 启动服务。检查配置不会注册客户端。请在面板或 Telegram 机器人的 **Экземпляры**（实例）中查看第一份报告。

```sh
retriever check -c examples/configs/management-hub.yaml
retriever check -c examples/configs/management-agent.yaml
```

## 添加设备与撤销访问权限

目前需要手动注册设备。[Telegram 机器人](telegram.md)中的 **QR-код**（二维码）按钮用于传输单个连接。在 Hub 注册设备需要单独的令牌。

1. 参照上面的示例，在 `management.hub.clients` 中添加新名称和唯一令牌。检查配置并使用新配置重启 Hub。通过安全渠道向设备提供 Hub 的 HTTPS 地址和该设备专用的令牌。
2. 在设备上设置 `management.agent.url` 和 `management.agent.token`，启动 Agent，等待 **Экземпляры** 显示首份报告。默认角色为 `monitor`，额外权限由客户端本地授予。
3. 如需撤销访问权限，请从 Hub 的持久配置中删除该记录或更换令牌。如果只剩一条记录，请更换令牌或关闭 Hub。使用新配置重启 Hub。若为计划内的令牌轮换，还需在 Agent 上设置新令牌，重启 Agent 并检查首份报告。

再次使用旧令牌请求时，运行中的 Hub 会返回 `401`。撤销令牌不会取消已下发的任务，也不会停止本地服务。为每台设备分配独立的 [SSH](ssh.md) 密钥，以便单独撤销。设备丢失时，还需在 SSH 服务器上撤销该密钥并结束其活动会话。

### 通过 Hub 二维码添加设备的方案设想

此功能尚未实现。建议二维码仅包含 Hub 的 HTTPS 地址和短期有效的一次性邀请。设备验证 Hub 证书，并将请求绑定到本机密钥。管理员核对两端屏幕上的验证码后确认设备，由 Hub 签发独立令牌。初始角色为 `monitor`。邀请中不包含 SSH 密钥。

连接中断后，仅同一台设备可重试该请求，且不会重复注册。未使用的邀请在取消或过期后失效。注册完成后，即使设备离线，管理员也能在 Hub 上撤销其令牌。重启 Hub 后，撤销结果仍应生效。

## 通过 SSH 上报

已有 [SSH 出口](ssh.md)的客户端可以复用同一会话发送报告。请参阅使用 `relay` 出口的 `branch` 客户端 [YAML](../../examples/configs/management-agent-ssh.yaml) 和 [ENV](../../examples/configs/management-agent-ssh.env) 示例。

```yaml
management:
  agent:
    url: ${HUB_URL}
    token: ${BRANCH_TOKEN}
    via: [relay]
    interval: 1m
    idleInterval: 10m
    wakeSsh: false
    allowControl: false
```

当 Hub 与 SSH 服务器位于同一台机器时，通过 SSH 出口连接的 `https://127.0.0.1:9200` 指向远端回环地址。证书中必须包含对应的 IP SAN。也可以使用证书覆盖的域名。在 `dns.mode: auto` 下由 SSH 服务器将该域名解析为 Hub 地址。

默认值 `wakeSsh: true` 允许为上报建立 SSH 会话。设为 `false` 时只使用现有会话的空闲通道。连接池休眠或所有通道都被占用时将跳过报告，不会因此回退到直连。此模式不会延长 `idleTimeout`。在第一次会话建立前状态可能一直是 `never`。

## 查看报告

在 Android VPN 模式下，上游计数器可能包含服务连接。TCP 汇总仅统计经 VPN 转发的数据流，不包括分流规则允许的直连。

在 Telegram 中点击 **Экземпляры**（实例），或在浏览器中打开 `/stats` 并选择实例。JSON 请求中的名称必须与配置完全一致。以下命令会提示输入面板密码。

```sh
curl -fu monitor 'http://127.0.0.1:9091/stats.json?instance=desktop&range=1h'
```

| 状态 | 含义 |
|---|---|
| `never` | 尚未收到报告 |
| `online` | 最近一次报告显示客户端活跃 |
| `idle` | 客户端报告处于空闲状态 |
| `stale` | 已连续两个预期间隔没有新报告 |
| `offline` | 收到停止通知或连续错过三次报告。禁止唤醒 SSH 时，仅因没有报告而产生的状态会保持在 `stale` |

Agent 启动时发送首份报告。活跃时使用 `interval`（默认 `1m`），空闲时使用 `idleInterval`（默认 `10m`）。间隔必须为整秒，范围从 1 秒到 24 小时。空闲间隔不能短于活跃间隔。有新流量或错误时可能提前上报。发送失败后重试间隔逐次增加，上限为 1 分钟与活跃间隔中的较小值。正常停止时，Agent 会在剩余的停止时限内尝试发送最后一份报告。

## 访问与存储

- Hub 根据 Bearer 令牌识别客户端记录。Agent 使用该令牌通过 HTTPS POST `/v1/report` 上报，启用远程管理后还会用它轮询 `/v1/control`。面板使用独立凭据。
- 报告包含版本、操作系统、架构、运行时间、临时配置标志、CPU 和 RSS，以及入口、出口、SSH、DNS、UDP、缓存统计和证书有效期。名称和监听地址可见，请勿在名称中包含秘密。报告中没有连接内容、YAML、凭据、密钥或日志。
- 单份报告上限为 128 KiB。列表过大时会缩减明细并设置 `partial: true`，保留总计。实际流量取决于入口数、会话数、上报频率和 HTTPS 开销。
- Hub 将最新报告以及最长 24 小时的图表数据保存在内存中，时间以 Hub 收到报告的时刻为准。面板上的 `history` 限制可查看的历史范围。不会补发缺失的采样点。重新启动 Agent 会重置其图表。重启 Hub 后所有报告清空。切换入口时保留 Agent 的运行时间和历史记录。更改 Hub 地址、令牌或角色后开始新的报告序列。
- 两个角色可以在同一进程中运行。上级 Hub 只接收当前进程本身的统计信息，不会收到其下级客户端的列表。

## 通过 Telegram 远程管理

Agent 默认只发送统计报告。需要管理时，请在客户端设置 `management.agent.role`。该角色适用于 Hub 机器人的所有管理员。Web 面板始终只读。客户端无需单独的机器人或入站管理端口。

在 Hub 上，进程所有者和 root 也可通过 [Linux 终端界面](install.md#终端界面)执行 Agent 允许的命令。目录读取令牌和面板密码不提供命令权限。

| 角色 | 允许的操作 |
|---|---|
| `monitor` | 只查看报告。Agent 不轮询任务 |
| [`diagnostics`](../../examples/configs/management-diagnostics.yaml) | 还可运行 Doctor 和检查公共域名的路由 |
| [`control`](../../examples/configs/management-control.yaml) | 还可重连 SSH 和开关已配置的入口 |
| [`admin`](../../examples/configs/management-admin.yaml) | 还可试用本地配置、确认、撤销或恢复启动配置 |

可省略 `allowControl`。如果保留旧版本的设置，`false` 只能与 `monitor` 搭配，`true` 必须显式选择其他三个角色之一。请先升级 Hub。旧版 Agent 仍可上报统计信息。

### 试用配置示例

客户端初始运行 SOCKS5，`with-http` 配置会在 3128 端口增加 HTTP 入口。请使用 Hub 示例中的同一个 `DESKTOP_TOKEN`。[ENV 示例](../../examples/configs/management-admin.env)用一个 `RETR_MANAGEMENT__AGENT__PROFILES` 变量设置试用配置。

```yaml
socks:
  name: apps
  listen: 127.0.0.1:1080
upstreams:
  - name: local
    type: direct
management:
  agent:
    url: ${HUB_URL}
    token: ${DESKTOP_TOKEN}
    via: [local]
    role: admin
    pollInterval: 15s
    rollbackTimeout: 5m
    profiles:
      with-http:
        upstreams:
          - name: local
            type: direct
        socks:
          name: apps
          listen: 127.0.0.1:1080
        http:
          name: build
          listen: 127.0.0.1:3128
```

1. 首次上报和轮询后，在 Hub 机器人中打开 **Экземпляры → desktop → Управление клиентом**。选择 **Пробные профили** 和 `with-http`，确认前核对客户端名称。
2. 点击 **Обновить** 查看结果。Agent 会验证配置，并通过试用配置选定的出口检查与同一 Hub 的连接。验证失败时保留当前配置。能连接 Hub 并不保证所有外部服务均可用。
3. 测试 3128 端口。在期限内选择 **Оставить пробный профиль** 并确认，或选择 **Откатить пробный профиль** 撤销。请预留下一次轮询所需的时间。只有 Agent 实际执行确认后才会停止计时。
4. 即使 Hub 不可用，Agent 也会在未收到确认时自行恢复之前的配置。如果端口被占用且无法恢复，Agent 会停止未经确认的服务，每 5 秒重试一次。已确认的更改和入口开关仅保存在内存中，直到重启或恢复原始配置。不会覆盖配置文件或桌面版保存的配置。

最多可配置 64 个本地试用配置。名称为 1–32 个 ASCII 字母、数字、`-`、`_` 或 `.`。每项必须包含完整的服务和出口。`management` 和 `telegram` 继承自当前实例，不得在试用配置中指定。每项都必须定义 `agent.via` 使用的出口名称。远程用户无法选择文件路径、发送任意 YAML、读取密钥或执行操作系统命令。

### 权限与传递

- Doctor 探测固定的 HTTPS 地址。域名检查只使用 DNS 和 SmartDNS 规则，不会向指定域名建立 TCP 连接。拒绝 IP 地址、URL 和本地名称。
- 只能开关客户端已配置的入口，Hub、面板、指标和反向 SSH 端口除外。使用直连出口时，即使关闭最后一个用户入口，Agent 也会继续轮询。若 `wakeSsh: false`，会保护最后一个能够唤醒休眠 SSH 连接池的入口。显式检查试用配置时可能会建立 SSH 会话。
- 高于 `monitor` 的角色使用客户端令牌向同一 HTTPS 地址发送 `POST /v1/control`。反向代理还需转发带 `Authorization` 的 `HEAD /v1/control` 以进行预检。轮询与统计报告相互独立。`pollInterval` 默认为 15 秒，范围 2–60 秒。`rollbackTimeout` 默认为 5 分钟，范围为 30 秒至 1 小时，且至少覆盖三个轮询周期。
- 每个客户端同时只能有一个未完成任务。任务领取期限为 120 秒，发出后等待结果的期限为 180 秒。Hub 验证客户端会话、配置版本和权限后，仅发送一次任务。响应丢失时结果可能未知，请先刷新详情。重启或重新配置 Hub 会清空队列。休眠中的 SSH 连接池可能错过任务。
- 改变状态的操作需要确认。按钮绑定到当前会话、实例和配置版本。本地临时配置生效时会阻止远程更改。Hub 只接收可选配置、入口和 SSH 出口的名称以及简短结果。本地机器人的 YAML 导出仍包含本地凭据，请限制管理员权限。
