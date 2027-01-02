# Retriever Desktop

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

Retriever Desktop 使用 Rust 与 GPUI Kit 构建。在同一个原生窗口中即可管理本地代理、[DNS](../docs/zh-CN/smart-dns.md)、[软件包和镜像仓库](../docs/zh-CN/routing.md)、TCP 隧道及 SSH 服务器。端口、出口、流量和图表直接显示在应用中，无需开启 Web 面板。

<p align="center">
	<a href="../assets/screenshots/zh-CN/desktop-home.webp"><img src="../assets/screenshots/zh-CN/desktop-home.webp" width="720" alt="Desktop 概览中的 SOCKS5、HTTP 和镜像入口及所用出口"></a>
</p>

<details>
<summary><strong>Desktop 界面截图</strong></summary>

**流量与连接**

<p align="center">
	<a href="../assets/screenshots/zh-CN/desktop-stats.webp"><img src="../assets/screenshots/zh-CN/desktop-stats.webp" width="720" alt="Linux 上的 Retriever Desktop 显示最近一分钟的流量和各入口的活跃连接"></a>
</p>

**配置文件与设置向导**

<p align="center">
	<a href="../assets/screenshots/zh-CN/desktop-profiles.webp"><img src="../assets/screenshots/zh-CN/desktop-profiles.webp" width="48%" alt="Desktop 中保存的配置文件和连接导入选项"></a>
	<a href="../assets/screenshots/zh-CN/desktop-wizard.webp"><img src="../assets/screenshots/zh-CN/desktop-wizard.webp" width="48%" alt="Desktop 设置向导中的连接模板"></a>
</p>

</details>

## 安装

在 [GitHub Releases](https://github.com/nikoano/retriever/releases) 中选择与系统和处理器架构匹配的 `retriever-desktop-` 文件。部分版本不提供 macOS 安装包。使用 Mac 时，请选择包含对应架构 `.dmg` 的最新稳定版（Intel 选 `amd64`，Apple Silicon 选 `arm64`）。运行前请按[签名验证说明](../SECURITY.zh-CN.md)核对版本标签，并将 `asset` 替换为完整的文件名。

| 系统 | 启动方式 |
|---|---|
| Windows x64 | 使用 `retriever-desktop-windows-amd64.msi` 为当前用户安装到 `%LOCALAPPDATA%\Programs\Retriever`，或直接运行免安装版 `retriever-desktop-windows-amd64-portable.exe`。 |
| Linux amd64 和 arm64 | 使用系统包管理器安装 `.deb` 或 `.rpm`。运行 AppImage 前需添加执行权限，例如 `chmod +x retriever-desktop-linux-amd64.AppImage`。如果系统没有 FUSE，可尝试使用 `--appimage-extract-and-run` 参数。 |
| macOS Intel 和 Apple Silicon | 打开 `.dmg`，将 `Retriever.app` 拖到“应用程序”目录并从那里启动。当前构建使用临时签名，未经 Apple Developer ID 签名和公证，Gatekeeper 可能阻止启动。 |

**从 EXE 迁移到 MSI。** 0.16.1 之前的内置更新程序会查找旧版 EXE。请关闭登录时启动，从托盘退出，在 Windows 的已安装应用中卸载旧版 Retriever Desktop，**选择“否”以保留数据**。安装经过验证的 MSI，按需重新启用登录时启动。仅使用便携版时无需卸载。

MSI 在安装前显示版本号和目录，在升级前显示当前版本和新版本。再次运行同一安装包可以修复或卸载。最后一步可以选择启动应用。

Linux 需要 X11 或 XWayland、Vulkan 驱动及兼容的 glibc。保存配置时，当前用户会话中的 Secret Service 密钥环必须可用且已解锁。托盘图标需要桌面环境支持 StatusNotifierItem。

使用 `--version` 或 `-V` 可输出桌面版版本号。遇到未知、不完整或互相冲突的参数时，应用会在打开主窗口之前报错。

## 首次通过 SSH 使用代理

1. 打开**设置向导 → SSH 代理**。如果账号允许密钥登录和到目标地址的 TCP 转发，就可以使用[已有的 OpenSSH 服务器](../docs/zh-CN/ssh.md)。
2. 填写地址、端口和用户名。**导入主机**可从 `~/.ssh/config` 中读取与别名精确匹配的 `HostName`、`Port`、`User` 和 `IdentityFile`。导入时会跳过 `Include`、`Match` 及外部命令。 默认用户名为 `retr`，端口为 `2222`。
3. 选择私钥文件、粘贴文本或使用 SSH Agent。自动模式将首次获取的服务器公钥固定到草稿中，首次连接可能遭遇冒充。也可输入已验证的公钥，或通过文件或文本提供 `known_hosts`。
4. 保留需要的端口。默认 SOCKS5 地址为 `127.0.0.1:1080`，HTTP 地址为 `127.0.0.1:3128`。清空相应字段可以跳过该端口。
5. 依次选择**打开编辑器**、**检查**和**保存**。启动配置后，在客户端应用中填写本地代理地址。YAML 检查无法确认出口是否可访问。运行网络诊断后，可在日志中查看结果。

在向导中选择**添加到草稿**可以继续添加路由。例如，多个本地端口可以共用一个 SSH 出口，另一个端口可使用外部 SOCKS5 代理。软件包客户端需要单独配置镜像 URL。每个进程支持一个软件包镜像和一个 SmartDNS 服务。更多选项见 [YAML 配置说明](../docs/zh-CN/configuration.md)和[示例](../examples/configs/README.zh-CN.md)。

如需为其他设备提供服务，请指定网络接口地址。启动前应核对身份验证、TLS、允许的网段和防火墙规则。Windows 上的普通 DNS 需要具体的监听地址，HTTP 站点支持内置主题。反向隧道可以在远程 SSH 服务器上开放端口，具体权限由服务器端的转发策略决定。

首次连接时，填写主机和端口，主机密钥字段留空，然后点击 **核对指纹**。通过独立渠道与管理员核对 SHA-256 指纹，确认后将公钥写入 `serverHostKey`。此步骤不会发送登录凭据。

## 统计

启动配置后打开**统计**。顶部卡片显示当前传输速率、活跃连接和错误数。流量、连接数、CPU 和 RSS 图表支持 1 分钟、5 分钟、1 小时和 24 小时四种范围。前两种每秒聚合一次，小时图每 15 秒聚合一次，全天图每 5 分钟聚合一次。积累两个数据点后会显示折线。100% CPU 代表一个逻辑核心。

向下滚动可查看入口、出口、SSH 队列、通道建立耗时以及每个会话的时长、RTT 和流量。每分钟从磁盘读取一次 TLS 证书的到期日期。页面底部显示 SmartDNS、UDP 和镜像缓存计数。入口和出口统计的是同一次传输的两端，请勿相加。

历史数据保存在内存中，停止内置实例后清除。无需启用 [Web 面板](../docs/zh-CN/dashboard.md)。`dashboard.history` 仅影响 Web 面板。

## 工具

- 点击**出口 IP** 下的出口名称时，Retriever 会通过所选出口访问 `https://api64.ipify.org/`，显示该服务看到的地址及响应时间。
- 可复制不含密码的 sh、PowerShell、Git、curl、Docker、npm、pip、Gradle 和 Maven 配置示例。选择**运行程序**会为指定进程设置代理环境变量，SOCKS5 使用 `ALL_PROXY`，HTTP(S) 使用 `HTTP_PROXY` 和 `HTTPS_PROXY`。应用需要支持这些变量。如有需要，请在应用中另行提供认证信息。
- 保存 Wi-Fi 的 SSID 可将网络与配置文件关联。存在关联时，Retriever 每 20 秒向系统查询一次当前网络名称。连接到已知网络会自动选择对应配置，并保留服务的运行或停止状态。试运行期间暂停自动选择。不同网络可以使用相同的 SSID，因此不能仅凭网络名称判断其可信度。

在 Windows 上，Retriever 使用原生 Wi-Fi API 读取当前网络名称。系统可能会请求[位置访问权限](https://learn.microsoft.com/en-us/windows/win32/nativewifi/wi-fi-access-location-changes)。如果权限被拒绝或 SSID 无法解码为 UTF-8 文本，则不会自动切换。仍可手动选择配置文件。

## 开发工具

打开**开发工具**并选择客户端。使用外部地址时无需 Hub、Agent 或运行中的配置。当前配置的按钮可填入监听地址。客户端使用本地端口时，对应服务需要保持运行。

1. 点击**检测**检查 `PATH` 和配置路径。可分别指定可执行文件和配置目录或文件。**保存路径**仅保存在桌面端。自定义路径时，请在相应会话中运行提供的 PowerShell 或 sh 命令，或在客户端指定相同路径。桌面端不会修改环境变量或项目。
2. 输入不带路径的镜像地址、代理地址或两者。凭据使用单独的字段，例外用逗号分隔。地址留空会跳过对应设置。共享镜像使用 `reader` 登录。
3. **测试地址**会从桌面端读取镜像测试响应的开头，并单独通过代理检查 Maven Central。**运行 --version** 启动所选程序。无需先安装工具即可预览和写入配置。
4. 点击**查看更改**，检查路径和值。替换已有值需逐项选择。Java 代理和 Maven 条目的关联字段需一起选择。确认后，桌面端检查文件是否已更改，再逐个原子替换。客户端配置文件可能明文保存密码，请限制访问。
5. **撤销**会预览反向更改。桌面端加密设置保存表单值及每个工具的最新一份备份。保留后续修改，跳过手动更改的字段。重置桌面端将删除备份，工具配置文件保持不变。

**当前设置**显示文件路径、当前连接设置和建议值。切换客户端、路径或 Docker 守护进程地址后，桌面端会重新读取文件。字段和预览中会显示密码和令牌，替换操作仍需在**查看更改**中选择。

Docker CLI 的**例外**字段支持 `localhost,127.0.0.1,192.168.0.0/16,cr.yandex,*.cr.yandex` 等列表。容器内的程序决定 `NO_PROXY` 是否支持 CIDR 和通配符。留空时保留原有的 `noProxy`。

对于 `mixed` 入口，启用**同一端口使用 HTTP 和 SOCKS5 (mixed)** 并输入 `http://proxy.example.org:7890` 后，`httpProxy` 和 `httpsProxy` 的建议值为该地址，`allProxy` 的建议值为 `socks5h://proxy.example.org:7890`。地址测试会检查这两种协议。该选项默认关闭，此时 HTTP 地址只更改 `httpProxy` 和 `httpsProxy`，SOCKS5 地址只更改 `allProxy`。

| 工具 | 适用范围 |
|---|---|
| Docker CLI | `DOCKER_CONFIG/config.json`，默认为 `~/.docker/config.json`。为所有守护进程或指定地址设置 `RUN` 和容器代理。远程构建必须能从容器访问该地址。拉取和 `FROM` 的镜像源在[构建端](../docs/zh-CN/containers.md)配置。 |
| Gradle | `GRADLE_USER_HOME`，默认为 `~/.gradle`。在 `gradle.properties` 设置代理，Gradle 7+ 在 `init.d/retriever.init.gradle` 设置 Maven Central 和插件门户。Wrapper 项目使用同一目录。初始化脚本执行前下载发行包。 |
| Maven | `~/.m2/settings.xml` 或 `mvn -s`。为 `central` 设置镜像和 HTTP 代理。切换前请检查企业 `mirrorOf` 规则。 |
| pip | `PIP_CONFIG_FILE` 或用户级 `pip.ini` / `pip.conf`。设置 PyPI 索引、代理和 `netrc` 主机条目。使用 `NO_PROXY` 设置例外。 |
| npm | `NPM_CONFIG_USERCONFIG` 或 `~/.npmrc`。设置仓库、限定路径的镜像令牌和代理，保留组织配置。 |
| Git | `GIT_CONFIG_GLOBAL` 或 Git 全局配置。设置 HTTP(S) 传输和主机例外。SSH 不受影响。 |
| pnpm | 与 npm 共用 `~/.npmrc`。仓库、令牌和代理更改可能影响两个客户端。 |
| Yarn 2+ | `~/.yarnrc.yml`。设置 npm 仓库、限定镜像地址的令牌和代理。Yarn Classic 使用不同格式。 |
| Bun | 用户级 `.bunfig.toml` 的 `install.registry`。 |
| uv | `UV_CONFIG_FILE` 或用户级 `uv.toml`。设置 PyPI 索引和 `netrc` 主机条目。如已设置默认 `[[index]]`，则保留并报告冲突。 |
| Cargo | 使用 `CARGO_HOME` 或 `~/.cargo` 下的 `config.toml` 和 `credentials.toml`。已有无扩展名文件优先。请同时选择稀疏索引地址和令牌。 |
| Go | 使用 `GOENV` 或用户级 Go 文件，仅更改其中的 `GOPROXY`。认证使用 `netrc`。请先检查私有模块设置。 |
| NuGet | 用户级 `NuGet.Config`。添加单独的 HTTPS 软件源并禁用默认 nuget.org。支持 HTTP 代理。 |
| Composer | 在 `COMPOSER_HOME` 下的 `config.json` 设置 Packagist，在 `auth.json` 设置 HTTP Basic。 |
| RubyGems 和 Bundler | RubyGems 使用 `~/.gemrc`，Bundler 使用 `BUNDLE_USER_CONFIG` 或 `~/.bundle/config`。分别配置镜像。 |

命令行、环境和项目配置可能影响结果。锁文件中的外部地址和脚本下载请参阅[镜像限制](../docs/zh-CN/sources.md)。

### Hub 目录

在**开发工具 → Hub** 中输入不含路径的 HTTPS 地址和[读取令牌](../docs/zh-CN/management.md#桌面端服务目录)。可选择私有 CA 的 PEM 文件。点击**刷新列表**。桌面端仅在请求时直接连接 Hub。确认**保存 Hub** 后，连接信息和用于比较的快照会加密保存。重启后请再次刷新。

在**客户端**或**模板**中选择兼容的服务。输入服务凭据、检查更改并确认写入。刷新后会显示新增、更改和不再可用的地址。要切换到新地址，请重新选择。刷新失败时隐藏目录按钮。**忘记 Hub** 会删除保存的连接和列表，保留工具设置。

### 模板

进入**开发工具 → 模板**，选择目标并点击**生成**。所有内容在本地生成，不连接集群、不应用配置、不执行命令。可逐项复制或另存为新文件，请合并到现有配置。预览中显示凭据。导出带密码的完整内容需要确认。文件仅限所有者访问，请勿提交到 Git。

- 使用远程 Docker 时，在**客户端 → Docker CLI** 设置构建代理。在**模板 → Docker Engine** 单独生成 Ubuntu 守护进程的配置。Docker Hub 透明镜像可能需要单独认证。BuildKit 有独立模板。
- k3s 使用 `registries.yaml`。containerd 2.x 和 k0s 使用 `config_path` 片段和四个 `hosts.toml` 文件，每个仓库一个。另有 Podman、CRI-O、Kubernetes Secret 和 PodSpec 片段。请检查[仓库回退行为](../docs/zh-CN/containers.md)及 Secret 的命名空间。
- Helm 和 Argo CD 使用 `mirror.sources.helm` 中的源名称。将 Debian 和 Ubuntu 的 APT、APK、DNF 片段合并到现有软件源并保留签名校验。
- Poetry 按项目设置软件源。第一条命令运行时会修改 `pyproject.toml`。**HTTP_PROXY** 为支持代理变量的客户端提供仅当前会话生效的 PowerShell 和 sh 命令。

## Telegram WEB

**设置向导 → Telegram WEB** 可设置域名、监听地址、TLS、网站、传输方式和限制。可选择直连、新建 SSH 或已有出口。向已有配置添加入口时，可用逗号分隔多个出口名称，顺序即连接顺序。密钥留空时，向导在生成 YAML 时创建新的 `dd` 密钥。编辑器和导出的 YAML 中会显示此密钥。

在 **配置文件 → Telegram WEB 访问管理** 中可选择已保存配置的入口。第一个密钥默认名为 `main`，其他密钥在 YAML 的 `keys` 列表中添加。点击 **链接和二维码** 并确认后，即可复制 `tg://webproxy` 链接或保存 PNG。此链接可在 Telegram 中打开并授予代理访问权限。使用环境变量的密钥也可在列表中查看、统计和禁用。分享链接要求域名与所选密钥值直接写在 YAML 中。其他密钥或字段中的变量不影响分享。撤销时会隐藏已打开的二维码，复制或保存 PNG 前会再次检查密钥状态。

保存配置或启动服务时，只检查已启用入口之间的地址及域名冲突。重新启用时会再次检查。开放端口提示中的地址不会重复。指定域名的 HTTPS 代理在客户端设置中使用 `tls.domain` 和入口端口。试运行会检查整个草稿。

本地配置运行时，每个密钥均可查看会话、不同 IP 数量、流量和上次使用时间。禁用会关闭相关连接，直至重新启用或重启 Retriever。永久撤销时，管理员须从 YAML 中移除该项。[密钥格式与入口要求](../docs/zh-CN/configuration.md#telegram-web)。

## 传输连接

1. 在**配置文件**中选择已保存的配置，点击**分享**。选择出口，核对地址并确认显示二维码。可以保存 PNG 或复制链接。密钥过长时只能复制链接。也可以在 [Telegram 机器人](../docs/zh-CN/telegram.md)中点击 **QR-код**（二维码），分享个人草稿中的出口。
2. 在另一台电脑的 Desktop 中打开**配置文件 → 传输连接**。粘贴链接并点击**预览**，或选择**从 PNG 读取二维码**。仅支持包含一个二维码的静态 PNG，最大 2048 × 2048 像素、8 MiB。
3. 核对协议和服务器地址，按需填写名称并点击**添加**。新配置不会自动启用。导入时只校验配置，不会连接出口。选中配置后可在**工具**中测试连接。

**链接和二维码包含明文凭据。** 请通过安全渠道传输，完成后清空剪贴板历史。建议为每台设备使用单独的密钥。同一密钥的所有副本都有相同的访问权限。

`retriever://v1/` 链接使用无填充 Base64URL 编码单个出口的 JSON。支持 SOCKS5、HTTP(S)、VLESS 和 SSH。SSH 需要未加密的 `privateKeyContent` 和显式指定的 `serverHostKey`。引用本地文件、环境变量、SSH 代理或包含反向转发的出口无法分享。客户端在 `127.0.0.1:7890` 创建本地 `mixed` 入口，禁用 UDP，无需密码。本机其他用户也可以访问。Agent 权限、Hub 令牌及服务设置保留在原设备上。

使用 [`httpsRelay`](../docs/zh-CN/configuration.md#httpsrelay) 时，请检查目标地址、中继名称和指定的 IP。订阅中的这些地址发生变化后需要重新导入。通过中继使用 SSH 时，请使用带已验证主机密钥的配置。SSH 向导首次获取主机密钥时会直连服务器。

使用 [turnRelay](../docs/zh-CN/configuration.md#turnrelay) 时请核对 TURN 地址或会议平台、接收端地址和密钥指纹。可在 YAML 中编辑 `turnRelay.meetingLink` 和 `provider` 来更换邀请链接。连接链接和二维码包含邀请链接及客户端私钥。含 `caFile` 的配置无法传输。应用支持静态 TURN 和本地验证 VK、Telemost 邀请链接。连接会议平台需要应用内的授权适配器。

会议邀请不会随订阅自动更新。所选邀请将保存为独立配置。更换会议需重新导入或编辑 YAML。请将会议链接粘贴到 `turnRelay.meetingLink`。订阅输入框会在下载前拒绝会议链接。

还可以粘贴 `socks5://user:password@proxy.example.org:1080`（特殊字符需百分号编码）或使用 TLS 或 REALITY 的 TCP `vless://` 链接，支持 Vision。REALITY 需要 `sni`、`pbk` 和 `sid`。`fp` 参数不会改变 Retriever 的 ClientHello。不支持 WebSocket、gRPC 或禁用 TLS 验证。

### 订阅

在同一输入框粘贴可信的 HTTPS 订阅地址。确认后 Desktop 直接下载每行一个链接的纯文本列表，也支持对整个列表进行 Base64 编码。上限为 512 KiB、128 个条目、每条链接 16 KiB。拒绝重定向及嵌套订阅。选择一个连接。订阅地址与配置文件一同保存在加密设置中。

选中配置时、以该配置启动时及选中期间每 6 小时自动刷新订阅，也可手动刷新。提供者可以更改选定协议和地址的访问凭据。应用更改前，Desktop 会通过新连接发送 `HEAD https://registry-1.docker.io/v2/` 进行检查。现有连接可能中断。如果检查失败、响应无效或找不到唯一匹配项，将保留原配置。若要更换出口地址，请重新导入。

**取消订阅**会保留当前配置。手动保存 YAML 会取消订阅。复制配置文件时，订阅仅保留在原配置中。

## 配置文件与退出

- **配置文件**支持新建、复制、选择和删除配置。同一时刻只有一个配置生效。各入口的开关状态与 YAML 分开保存。在另一台机器导入 YAML 后，请检查所有端口及文件路径。
- **试运行**只在内存中应用临时配置。可以将其另存为新配置，或恢复先前的配置。从 [Telegram](../docs/zh-CN/telegram.md) 应用的临时配置也遵循此规则。机器人按需启用，只有自行轮询 Telegram 的实例才需要单独的机器人令牌。如需[通过 Hub 监控](../docs/zh-CN/management.md)，桌面版只需配置 Agent。
- **导出配置**会将已保存的 YAML 以明文写入文件，其中可能包含密码、令牌及内嵌密钥。外部密钥文件只导出路径。相对路径以应用数据目录为基准。
- 托盘可用时，关闭窗口默认会将程序隐藏到托盘。选择**退出**可停止程序。登录时自动启动、启动时最小化以及自动连接上次的配置可以单独设置。 在 Windows 上，最小化后窗口保留在任务栏。从托盘恢复时保留最大化状态。

`settings.json` 保存加密后的设置和配置。Windows 使用当前用户的 DPAPI。macOS 和 Linux 分别通过钥匙串和 Secret Service 保存加密密钥。免安装模式使用相同的数据目录。自 0.20.1 起，Linux 新建的设置使用 v2 格式，密钥与设置目录的真实路径绑定。迁移到其他目录前请先导出配置，单独复制 `settings.json` 无法完成迁移。旧版 Desktop 无法读取 v2。已有的 v1 文件沿用原格式和用户级共享密钥。重置时该密钥保留在 Secret Service 中。

桌面版可直接读取第 1 版 `settings.json`，无需转换。遇到未知版本时会报错并保留原文件。

| 系统 | 数据目录 |
|---|---|
| Windows | `%APPDATA%\Retriever` |
| Linux | `$XDG_CONFIG_HOME/retriever-desktop` 或 `~/.config/retriever-desktop` |
| macOS | `~/Library/Application Support/Retriever` |

**重置设置**会删除配置和偏好。**清空缓存**可单独删除镜像中已完成的缓存条目。卸载 MSI 前请关闭登录时启动并从托盘退出。Windows Installer 会保留配置文件和设置。外部文件和 Windows 服务需单独管理。

每个配置文件都有独立的内存 YAML 草稿。切换配置（包括因 Wi-Fi 变化自动切换）时，未保存的内容会保留，切回时自动恢复。删除配置、重置或退出程序时清除相应草稿。试运行配置保存失败后，可解决问题再重试。编辑时如果配置发生切换，Desktop 会拒绝过期的操作。再次保存或删除之前，请先确认配置名称。

## Linux 和 Windows 上的 VPN

1. 选择配置文件并停止 Desktop 的本地服务。在**设置 → 系统网络**中启用 **VPN 模式**。
2. [选择通过 VPN 的流量](#分流)。默认情况下，所有应用的流量都通过 VPN。
3. 在 **VPN 路由**中选择已启用的 SOCKS5、HTTP(S) 或 `mixed` 入口作为 **VPN 默认入口**。只有一个符合条件的入口时可以留空。使用 [OpenSSH 示例](../examples/configs/ssh-openssh.yaml)时请选择 `socks`。Desktop 使用该入口的 `via` 链。DNS 模式应为 `auto` 或 `doh`。
4. 如需指定**其他 VPN 入口**，每行填写一条规则。例如，`example.org=relay` 让域名及其子域名使用入口 `relay`，`192.0.2.0/24=backup` 让该网段使用入口 `backup`。两者都必须存在于配置文件中。这些规则只为 VPN 流量选择入口，不授予直连权限。VPN 出口链中禁止使用 `direct`，包括备用出口。
5. 点击**保存设置**或顶部栏的**保存**。两个按钮都会保存所有设置。核对哪些流量可以直连并确认更改。点击**启动 VPN**。**VPN 已开启**表示隧道已启动，实际连通性仍取决于服务器。点击**断开 VPN**即可停止。要再次运行普通服务，请在设置中关闭 VPN 模式。

VPN 影响整台计算机。请确保流量被阻断后仍能访问设备。Desktop 在启用保护前通过当前 DNS 解析服务器名称，每个出口使用的 IP 在断开前保持不变。服务器更换 IP 后需重新连接。SSH 和 TLS 验证仍使用原始名称。

[TUN 核心](../docs/zh-CN/tun.md)处理 IPv4 和 IPv6。VPN 运行时不会启动配置文件中的本地端口、Telegram、Hub 或 Agent。应用更新、订阅刷新及 Wi-Fi 配置自动切换会暂停。独立 Windows 服务不管理此 VPN。

### 分流

在**选择通过 VPN 的流量**中，**应用或目标地址**匹配任一列表即可。例如，如果同时列出浏览器和 `example.org`，则浏览器的所有连接以及其他应用对 `example.org` 和其子域名的访问都算匹配。

| 模式 | 匹配 | 未匹配 |
|---|---|---|
| 全部通过 VPN | VPN | VPN |
| 仅所选流量通过 VPN | VPN | 直连 |
| 除所选流量外，全部通过 VPN | 直连 | VPN |

后两种模式要求至少在任一列表中添加一条记录，每行一条。**全部通过 VPN** 模式会保留两个列表，选择路由时忽略其中的内容。所有配置文件共用 Desktop 的模式、列表和入口设置。更改模式或修改生效的列表时，Desktop 会再次要求确认。通过窗口或托盘启动前，请先保存或取消 VPN 更改。

- **应用。** 点击**选择文件**，或填写可执行文件的绝对路径，不加引号和参数。Windows 需要使用本地 EXE 文件。例如，Linux 可填写 `/usr/bin/firefox`，Windows 可填写 `C:\Program Files\Example\app.exe`。匹配对象是持有网络套接字的进程，可能是浏览器的辅助进程、系统服务或脚本解释器。Linux 通过 `/proc` 查找进程，Windows 使用 TCP 和 UDP 表以及 EXE 路径。如果选择路由需要识别进程但无法识别，则通过 VPN 连接。若目标地址匹配，无需确定进程即可判定匹配。
- **域名和网段。** 填写不含协议、路径和端口的域名、IP 地址或 CIDR 网段，如 `example.org`、`192.0.2.5` 或 `2001:db8::/32`。域名规则包含子域名。当同一个 IP 对应的域名规则相互冲突时，新连接会被阻止，直到冲突的映射过期。已建立的 TCP 连接保留原路由。
- **DNS。** 53 端口的查询使用 DoH。访问解析器时，路由取决于查询的域名和可用的进程信息。收到应答后才能判断返回的 IP 是否属于指定网段。使用系统解析器时，Retriever 可能只能识别解析器进程，无法识别原应用。应用自带的加密 DNS 或过期的缓存可能使域名无法匹配。此时在**仅所选流量通过 VPN** 模式下，如果没有匹配其他规则，连接就会走直连。如果不能接受直连，请选择**全部通过 VPN**。设置应用列表后，发往隧道系统 DNS 地址的查询默认通过 VPN，域名规则可以改变这个选择。当 VPN 服务器不可用时，即使直连应用也可能需要添加域名例外才能解析名称。
- **UDP。** 通过 VPN 路由传输普通 UDP 和 QUIC 时，首个出口必须是支持 UDP ASSOCIATE 且未设置 `httpsRelay` 的 SOCKS5。SSH、HTTP(S) 和 VLESS 无法转发这些数据报。由于其他进程可能复用本地端口，Retriever 会在收发直连 UDP 数据报时重新检查路由。若不再允许直连，转发就会停止。应用可能需要重新建立连接。

**直连时，目标服务器可看到您平时使用的 IP 地址。** 数据包仍先进入本地 TUN 设备，再由 Retriever 通过普通网络发起直连。VPN 服务器不可达时，只要本地 TUN 仍在运行，允许直连的流量就可能继续传输。接口消失或 Desktop 崩溃时，直连路径也会中断。恢复网络时请留意断网保护的状态。

### 系统要求和恢复

- **Linux** 需要 `/dev/net/tun`、IPv6、支持 JSON 的 iproute2、支持表注释的 nftables，以及授予 Desktop 和子进程 `ip`、`nft` 的 `CAP_NET_ADMIN` 权限。仅向 Desktop 可执行文件授权可能无法让子进程继承权限。应用启动的其他程序也可能继承 ambient 权限。启用 systemd-resolved 时需要 `resolvectl` 和设置链路 DNS 的权限。Desktop 创建独立路由表及 nftables 表 `inet retriever_desktop_vpn`，不会修改 `/etc/resolv.conf`。
- 在 Linux 上，全局模式需要 `ip rule` 的优先级 1 可用。分流模式需要优先级 1 和 2 均可用，内核支持 `nft_socket`，并且进程能够使用 `CAP_NET_ADMIN` 设置 `SO_MARK`。应用规则需要有权访问相应进程的 `/proc/<pid>/fd` 和 `/proc/<pid>/exe`。
- **Windows x64** 需要管理员权限和官方签名的 AMD64 [Wintun 库](https://www.wintun.net/)，路径为 `%SystemRoot%\System32\wintun.dll`。MSI 和便携版 EXE 均不包含该 DLL。Desktop 创建临时 Wintun 适配器，在该适配器上设置 DNS，并通过原有接口路由至服务器。其他适配器上的更具体路由可能导致部分目标被阻断。 创建隧道路由和出口例外时，Retriever 会显式关闭路由发布和地址自动配置。
- **断网保护**始终开启。除 Retriever 获准建立的直连以及回环、DHCP、IPv6 ND 和出口服务器等例外外，绕过隧道的流量都会被阻断。SOCKS5 允许服务器 IP 使用除 53 之外的动态 UDP 端口。Linux 按 UID 限制出口例外。Windows 在建立连接时检查应用程序。
- 从睡眠唤醒或检测到 IP 变化后，Desktop 会在断网保护下重新创建适配器。如果恢复失败，流量可能继续被阻断。正常断开或退出时移除规则。崩溃后阻断可能持续到恢复完成。保护不涵盖系统重启或筛选器重置。Windows 的 [WFP 静态筛选器](https://learn.microsoft.com/en-us/windows/win32/fwp/object-management#object-lifetimes)也会在 Base Filtering Engine 停止时移除。
- 崩溃后请使用同一用户和所需权限启动应用，点击**恢复网络**。若界面不可用，请关闭 Desktop，在 Linux 上运行 `retriever-desktop --restore-vpn`，或在 Windows 安装目录运行 `retriever.exe --restore-vpn`。便携版请使用实际文件名。恢复完成前请保留数据目录中的 `vpn-restore.json`，该文件仅记录会话 ID 和出口地址，不含密码或密钥。

## macOS 上的 VPN

VPN 需要 macOS 12 或更高版本及包含已签名系统扩展的应用。普通临时签名 DMG 支持本地代理和 DNS。在 App Store 之外分发时使用应用内的 Network Extension（[TN3134](https://developer.apple.com/documentation/technotes/tn3134-network-extension-provider-deployment)）。

1. 将签名应用安装到 `/Applications`。在设置中启用 VPN 模式。如果有多个入口，请选择一个 SOCKS5、HTTP(S) 或 mixed 入口。保存 VPN 模式时，Desktop 会关闭自身的系统代理和 DNS 选项。
2. 入口必须只有一个支持链接导出的远程上游。支持 SOCKS5、HTTP(S)、使用未加密内嵌 `privateKeyContent` 和 `serverHostKey` 的 SSH，以及使用 TLS 或 REALITY 的 VLESS。不支持文件密钥、SSH Agent、多个上游或 `direct`。
3. 点击“启动 VPN”。在 macOS 设置中允许系统扩展，按提示重试并允许添加 VPN 配置。请从 Retriever 启动连接。保存在 macOS 中的配置不含密码或密钥。启动时只将选定上游和 DNS 设置传入扩展。其他上游及管理设置留在 Desktop 中。
4. 点击“断开 VPN”或通过菜单退出应用。如果 Desktop 异常退出，请在 macOS 设置中检查 VPN。Desktop 再次启动时会检查自己的连接状态。

IPv4 和 IPv6 全隧道保留 macOS 系统例外。不支持分流，也没有独立的断网保护。断开后流量可能直连。仅发送到隧道 DNS 地址的查询由 DoH 处理。其他 DNS 服务器的流量按普通规则转发（[TN3120](https://developer.apple.com/documentation/technotes/tn3120-expected-use-cases-for-network-extension-packet-tunnel-providers)）。普通 UDP 需要支持 UDP ASSOCIATE 且未设置 `httpsRelay` 的 SOCKS5。扩展不启动本地服务或 Telegram。

### 构建 VPN 版本

使用同一团队的两个 [Developer ID](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.networking.networkextension) 描述文件，分别对应 `io.github.nikoano.retriever` 和 `io.github.nikoano.retriever.tunnel`，都需要 `packet-tunnel-provider-systemextension`。应用还需要 `com.apple.developer.system-extension.install`。共享应用组为 `TEAMID.io.github.nikoano.retriever`。密钥和描述文件应保存在仓库之外。

构建需要 Apple 开发者工具及 Python 3.11 或更高版本。以下命令在 Apple Silicon 的仓库根目录执行。Intel 请将 `arm64` 改为 `amd64`。请替换为自己的证书及描述文件路径。

```sh
export MACOSX_DEPLOYMENT_TARGET=12.0
export RETRIEVER_MAC_IDENTITY='Developer ID Application: Example (TEAMID1234)'
export RETRIEVER_MAC_PROFILE="$HOME/signing/Retriever.provisionprofile"
export RETRIEVER_TUNNEL_PROFILE="$HOME/signing/Tunnel.provisionprofile"
export RETRIEVER_TUNNEL_BINARY=target/release/retriever-packet-tunnel
cargo build --locked --release -p retriever-desktop
cargo build --locked --release -p retriever-apple --features provider --bin retriever-packet-tunnel
bash desktop/packaging/macos.sh target/release/retriever-desktop arm64 dist
```

分发前请将 DMG 提交给 Apple 公证并使用 `stapler` 附加凭证。请使用签名 DMG 手动更新此版本。未设置示例中的 `RETRIEVER_*` 变量时构建普通 DMG。启用 `build_macos` 时 GitHub Actions 还会单独编译扩展，不使用所有者的密钥。普通 DMG 不包含扩展。

## 系统代理和 DNS

全新安装时两项均默认关闭。启用后，这些选项在配置运行期间影响使用系统网络设置的应用。更改网络设置可能需要额外权限。

- 系统代理使用第一个监听回环地址、未启用 TLS 和认证的 HTTP 或 `mixed` 入口，例如 `127.0.0.1:3128`。
- 系统 DNS 要求 `smartDns.plain` 在回环地址的 53 端口监听 TCP 和 UDP。上游 DoH 请选择 `auto` 或 `doh` 模式。为防止 DNS 循环，所有 SSH 服务器及代理出口都必须使用 IP 地址。
- Windows 的 DNS 配置需要网络适配器名称，例如 `Wi-Fi`。Linux 通过 GNOME `gsettings` 设置代理，通过 NetworkManager `nmcli` 设置 DNS，需要活动设备的名称，例如 `wlan0`。macOS 的两项设置均需填写网络服务名称，例如 `Wi-Fi`。

停止时，Retriever 会恢复之前的设置，并保留之后的手动更改。异常退出后，下次启动时会再次尝试恢复。在恢复完成前，请保留数据目录中的 `system-restore.json`。

如果操作系统拒绝网络设置，应用会尝试恢复之前的工作配置。即使恢复失败也会关闭端口。解决问题后，点击 **恢复网络** 或重新启动程序。永久路由变更也会更新 Telegram。试运行期间机器人保留原始路由。访问设置不同的临时机器人无法读取原始配置。

## 睡眠唤醒或网络切换后

服务运行时，桌面版约每 5 秒检查一次本地 IP 地址。地址集合发生变化或两次检查相隔至少 15 秒时，应用会等待网络稳定。没有可用地址时，会等待地址出现。如果路由切换后 IP 地址相同且没有明显的停顿，可能无法检测到这次切换。

桌面版会清除 DNS 缓存和出口重试等待时间，并行检查现有 SSH 会话，每个会话最多等待 3 秒。正常会话保持连接，连接池按需替换失效会话。已中断的传输可能需要客户端重新发起。Telegram 会保留当前对话和临时配置并恢复轮询。独立的 Windows 服务也会执行相同的检查。

恢复连接不会覆盖操作系统的设置。如果此 Wi-Fi 绑定了其他配置文件，仍按原有规则切换。

## 更新

启用启动时检查后，桌面版每天再次检查。已保存的配置支持[通用配置](../docs/zh-CN/configuration.md)中的 `updates`。`auto` 模式使用当前配置的出口，无需启动本地端口。`updates.enabled: false` 时仍可手动检查。可在设置中选择直连。显式更新代理优先于配置中的路由。

使用 Retriever 的 GitHub Releases 镜像时，启用相应开关并填写 HTTPS 根地址，例如 `https://mirror.example.org`。地址留空时使用 YAML 中的 `updates.mirror` 和 `updates.auth`。配置中的凭据不会发送给其他地址。

可在**设置**中手动检查 GitHub 发行版，也可启用启动时检查。安装更新需要确认。内置更新程序需要 `PATH` 中的 Cosign 3 验证已签名的 `SHA256SUMS`。签名和校验和都通过验证后才能更新。

在 macOS 上，应用会在 GitHub 上查找包含对应架构 DMG 的最新稳定版。使用 HTTPS 镜像时，应用只检查 URL 或 `latest.txt` 指定的版本。只有该版本高于已安装版本且 `SHA256SUMS` 列出了对应架构的 DMG 时，应用才会提示更新。

如使用 HTTPS 镜像，可以指定版本目录 `https://mirror.example.org/v0.15.1`，也可指定镜像根目录，其中的 `latest.txt` 需包含版本标签 `v0.15.1`。每个版本目录需提供以原文件名保存的安装包、`SHA256SUMS` 和 `SHA256SUMS.sigstore.json`。通过已启动的入口下载时，可将更新代理设为 `socks5h://127.0.0.1:1080`。检查更新前请先保存设置。

在 Windows 上，已安装的客户端会停止连接，恢复网络设置，再将经过验证的 MSI 交给 Windows Installer。安装包保留在 `%LOCALAPPDATA%\Retriever\Updates`。安装完成后通过快捷方式打开应用。手动更新时，请先从托盘退出再运行新版 MSI。便携版需要应用目录的写入权限。辅助进程在程序退出后替换 EXE，启动失败时会尝试恢复旧文件。Windows 服务单独更新。

更新 AppImage 或 `Retriever.app` 需要对应用目录具有写入权限。新版启动失败或启用自动连接时所选配置启动失败，更新程序会尝试恢复旧版。对于 DEB 和 RPM，应用通过 `xdg-open` 将已验证的包交给系统处理，同时保留在数据目录的 `updates` 子目录中。

版本检查和下载在后台运行。交给安装程序之前，停止服务或退出应用会取消下载。首次 Cosign 验证需要访问 Sigstore 信任服务，离线复核使用独立本地缓存中已验证的信任根。

## 独立的 Windows 服务

如需在用户登录前运行，请使用可信的 EXE 单独安装 `Retriever` 服务。以管理员身份启动 PowerShell，准备一份[配置文件](../docs/zh-CN/configuration.md)，端口必须空闲且与桌面应用及其他服务使用的端口不同。

```powershell
$exe = ".\retriever-desktop-windows-amd64-portable.exe"
Start-Process $exe -Wait -ArgumentList '--install-service "C:\Retriever\server.yaml"'
Get-Service -Name Retriever
```

安装程序会在当前环境中展开变量，并将快照保存到 `%ProgramFiles%\Retriever Service\private\config.yaml`。文件可能包含敏感信息，访问权限由 Windows ACL 限制。服务使用 `LocalService` 账号自动启动，工作目录为 `%ProgramFiles%\Retriever Service\data`。外部密钥和证书应允许该服务读取，建议使用绝对路径。

- 更新时，将 `$exe` 指向服务目录以外的新版可信 EXE，然后执行 `Start-Process $exe -Wait -ArgumentList '--update-service'`。配置快照保留。
- 执行 `Start-Process $exe -Wait -ArgumentList '--remove-service'` 卸载服务。非空的 `data` 目录会保留。
- 修改图形界面的配置或原始 YAML 不会改变服务配置。手动修改快照会阻止更新及卸载。要更换配置，请重新安装服务。若卸载后仍有 `%ProgramFiles%\Retriever Service`，请在重新安装前将整个目录连同其中的 `data` 移至安全位置。安装程序会重新创建父目录。

## 检查和构建

在仓库根目录运行以下命令。

```sh
cargo test --locked -p retriever-desktop
cargo clippy --locked -p retriever-desktop --all-targets -- -D warnings
cargo build --locked --release -p retriever-desktop
```

[GitHub Actions](../.github/workflows/build.yml) 使用独立运行器构建各平台的软件包。若需构建 macOS 包，请在[手动运行](../CONTRIBUTING.zh-CN.md#github-actions)时启用 `build_macos`。本地打包脚本为 [linux.sh](packaging/linux.sh) 和 [macos.sh](packaging/macos.sh)。Linux 上的测试与交叉编译不能确认 Windows 和 macOS 的真实桌面环境中的托盘、安装和网络设置行为。 Windows 构建使用 [MSI 定义文件](packaging/windows.wxs) 和 WiX Toolset 3。
