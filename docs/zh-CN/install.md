# 在 Linux 上安装 Retriever

[English](../en/install.md) · [Русский](../install.md) · [简体中文](install.md)

Retriever 可在使用 systemd 或 OpenRC 的 Linux amd64 和 arm64 系统上作为服务运行。安装需要 root 权限。下载发行版需要 `curl`、受信任的 CA 证书和 `sha256sum`。安装程序使用 `runuser` 或 `su`（包括 BusyBox 的 `su`）验证配置。安装脚本可在符合 POSIX 标准的 sh 中运行，包括 BusyBox ash。在 Alpine 上，请以 root 身份执行命令，省略 `sudo`。

已在运行 Ubuntu 22.04、Debian 12、Rocky Linux 9 以及 Alpine 3.22 和 3.24 的独立 amd64 虚拟机中测试安装和服务管理。每次测试都使用发行版自带的 systemd 或 OpenRC，运行两个 Retriever 实例，并从本地 HTTPS 服务器下载发行文件。测试期间无需访问 GitHub。

## 首次安装

项目在 GitHub 上发布版本后，可用以下命令从最新版本下载 `install.sh` 并以 root 身份运行。

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install
```

如需先审查脚本，可单独下载 `install.sh`，检查后执行 `sudo sh install.sh install`。

如需安装指定版本，请从同一版本的发布页下载 `retriever-linux-amd64` 或 `retriever-linux-arm64`，以及 `SHA256SUMS`。以下示例在下载目录中校验 amd64 二进制文件。

```sh
grep '  retriever-linux-amd64$' SHA256SUMS | sha256sum -c -
```

校验和一致后，为二进制文件添加执行权限并安装服务。

```sh
chmod +x retriever-linux-amd64
sudo ./retriever-linux-amd64 install
```

每次为安装或更新下载二进制文件时，安装程序都会校验 SHA-256。若安装程序能通过系统 `PATH` 找到 `cosign`（如 `/usr/local/bin/cosign`），它会从镜像地址中读取 `vX.Y.Z` 标签，或查询 GitHub 最新版本的标签，再下载该标签下的文件，并使用 Cosign 3 验证二进制文件的签名。验证范围包括 Retriever 的发布工作流、版本标签和 GitHub OIDC 签发者。若无法确定标签、下载签名或验证签名，安装程序会在运行新的二进制文件前停止。

如果没有安装 `cosign`，安装程序会发出警告并继续安装或更新。此时只检查同一版本提供的 SHA-256 校验和。这项检查可以发现文件损坏，无法确认发布者身份。

自动签名验证仅适用于下载的二进制文件。要在运行前[使用 Cosign 验证安装脚本](../../SECURITY.zh-CN.md#验证发布版本)，请从指定版本的发布页下载脚本和签名。分支中的脚本可能与签名的 `install.sh` 不同。使用本地二进制文件执行 `install` 无需联网。

安装程序会创建系统用户和用户组 `retriever`，再以该用户的身份验证配置。若验证失败，安装程序会在安装二进制文件或注册实例前停止，并保留事先准备好的配置。

验证通过后，安装程序将二进制文件安装到 `/usr/local/bin/retriever`，设置服务开机自启并立即启动。只有在 `/usr/local/bin/retr` 未被占用时才会创建这个符号链接。如果该名称已被占用，请将本指南中的 `retr` 替换为 `/usr/local/bin/retriever`。

再次执行 `install` 会保留现有二进制文件和 YAML 配置，重写服务定义并重启服务。如果安装路径上的二进制文件已被其他程序替换，安装程序会停止。请先确认该文件属于哪个程序，再处理冲突。

如果 `/etc/retriever/config.yaml` 不存在，安装程序将在 `127.0.0.1:1080` 启动直接访问互联网的 SOCKS5 代理，所有本地用户均可连接。首次安装也可使用预先准备的 YAML 或 `install -i` 向导选择其他模式。

安装、更新和卸载操作应逐一执行。

## 终端界面

交互式安装需要终端。在分配了 TTY 的 SSH 会话中，即使通过管道传入脚本，安装程序也从 `/dev/tty` 读取输入。

安装程序在下载 Retriever 前检查终端访问权限。如果向导无法控制终端，安装程序会在更改系统前退出。在 root 终端中也可省略 `sudo`。

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install -i
```

不带 `-i` 的安装保持非交互方式。使用 `-i` 时，向导在首次启动前准备 YAML。取消向导即停止安装。以服务用户身份验证失败时，安装程序恢复原有 YAML。命名实例可使用 `sudo retr install -i --instance office`。各实例需要不同的端口。

安装后可通过以下命令直接打开对应功能。

```sh
retr tui
retr setup -c ./config.yaml
retr env
```

命令行帮助、检查结果和终端菜单依次读取 `LC_ALL`、`LC_MESSAGES` 和 `LANG`，使用首个非空值。支持英语、俄语和简体中文。例如，`LC_ALL=zh_CN.UTF-8 retr tui` 可选择简体中文。未设置或无法识别语言时，帮助和检查结果使用英语，终端菜单、安装程序和更新提示使用俄语。远程 Agent 的回复和第三方工具的诊断信息保留原语言。

- `retr tui` 打开菜单。方向键移动光标，空格切换选项，Enter 打开项目，Esc 返回上一步，Y 或 Д 确认写入。退出终端界面不会停止运行中的服务。
- `retr setup` 创建或编辑 YAML。显式指定的 `-c` 或 `--instance` 优先于 `RETR_CONFIG` 和已安装的 `/etc/retriever/config.yaml`。未指定路径且没有服务主配置时使用当前目录中的 `config.yaml`。添加配置段会重新生成 YAML，原注释不保留。精确修改时可通过 `$EDITOR`（不含参数的程序名，默认为 `vi`）打开含密钥的草稿。向导保留一份权限为 `0600` 的备份 `<path>.retr.bak`。如果文件未再次修改，可在向导中撤销。重启已注册的服务需要单独确认。
- 监听地址可以选择 `127.0.0.1`、`0.0.0.0` 或手动输入 IPv4 或 IPv6，端口单独设置。文件字段支持输入路径或浏览运行 TUI 的机器上的文件。Enter 打开目录或选择文件，Backspace 返回上级，`/` 按名称搜索。SSH 文本模式支持多行粘贴，Ctrl+N 插入换行。
- **输入和预览均显示机密信息。** 内嵌密钥作为明文写入 YAML。使用 [SSH 自动验证](ssh.md) 创建配置时需能连接到服务器。
- `retr env` 以当前用户身份运行，无需启动服务、Agent 或 Hub。Tab 切换列，空格为每个客户端选择镜像或代理。地址可手动输入，也可来自本地 YAML 入口或 [Hub 目录](management.md#桌面端服务目录)。写入前可以设置公共参数和独立参数、检查连接并选择替换项。[模板](../../desktop/README.zh-CN.md#模板)只保存到新文件，不执行命令。
- 表单和每个工具的最近一次备份以**明文**保存在 `$XDG_CONFIG_HOME/retriever/environment.json`（默认 `~/.config/retriever/environment.json`，权限 `0600`）中，可能包含密码。保存 Hub 令牌需要单独确认。撤销时会跳过随后手动修改的字段。如果多个工具对同一文件的更改不同，需要分别配置。

个人工具使用普通用户身份配置。概览和 Hub 报告通过 HTTP(S) 读取 `dashboard`，收到 401 响应后单独输入凭据。仅在统计界面打开时自动刷新。

### 本地进程与 Agent 管理

在 Linux 带 TTY 的 SSH 会话中，`retr tui -c ./config.yaml` 可管理通过 `retr run -c ./config.yaml` 启动的进程。已安装的服务使用 `sudo retr tui`，命名实例使用 `sudo retr tui --instance office`。仅通过环境变量启动时，进程工作目录中的 `config.yaml` 路径用作标识。每个实例需要单独的路径。更新二进制文件后，进程下次启动时会建立新的本地通道。

**进程与 Agent 管理** 无需 Telegram 或 `dashboard`。抽象 Unix 套接字仅允许同一网络命名空间中的进程所有者和 root 访问。权限包括读取密钥和切换服务。不同所有者应使用独立的系统账号。网页面板保持只读。

- 可查看当前入口、出口、SSH 会话、证书、缓存、DNS 解析器、SmartDNS 来源和 GeoIP。可检查域名、更新来源、清理 DNS 和镜像缓存或重新连接 SSH。重新连接可能会中断传输。
- **Hub · 管理 Agent** 显示权限和最近的任务结果。[角色](management.md) 由 Agent 指定。确认后任务进入队列，Agent 轮询 Hub 后刷新即可查看结果。
- **Retriever 配置** 打开文件草稿，支持模板、嵌套字段编辑、添加与修改机器人配置和导出单个兼容出口的二维码。主菜单可以生成 UUID 和 REALITY 密钥。启动或临时配置的副本包含密钥和展开后的环境变量。
- **临时应用 · Doctor 和回滚** 在服务进程的环境和工作目录中检查草稿。机器人的配置和路由保持不变。检查通过后有 90 秒确认。定时试运行将在 `telegram.rollbackTimeout`（默认 5 分钟）后恢复之前的可用配置，即使 SSH 断开也会执行。进程管理菜单可取消定时器、立即回滚或恢复启动配置。无定时器的更改持续到重启或手动替换为止。保存 YAML 文件需要单独操作。

如果 TUI 试运行无法回滚（例如原端口被占用），Retriever 会关闭未经确认的入口，每 5 秒重试一次。如果之前使用的是临时配置，恢复失败时还会尝试启动时的配置。

## 服务管理

```sh
sudo retr status
sudo retr logs
sudo retr stop
sudo retr start
sudo retr restart
sudo retr disable
sudo retr enable
```

`enable` 和 `disable` 控制服务是否开机自启。`logs` 显示 journald 中最近的 100 行日志，在 OpenRC 上则读取 `/var/log/retriever.log` 的最后 100 行。也可以使用标准的 `systemctl` 和 `rc-service` 命令。

如果服务启动失败，请运行 `sudo retr logs` 查看日志。例如，端口冲突可能导致 OpenRC 反复重启子进程。在两次尝试之间，`retr status` 会显示 Retriever 已退出。两个命令都接受 `--instance office` 参数，可用于指定实例。

停止或重启服务时，请为[正在进行的传输](configuration.md#优雅关闭)留出足够的完成时间。服务管理器的停止超时时间必须大于 Retriever 的 `shutdownTimeout`，后者默认为 `30s`。

配置文件的属主和属组为 `root:retriever`，权限为 `0640`。请确保服务账户有权读取密钥和证书。修改 YAML 文件后，请验证配置并重启服务。

```sh
sudo -u retriever sh -c 'cd /var/lib/retriever/config && retriever check --config /etc/retriever/config.yaml'
sudo retr restart
```

服务以工作目录 `/var/lib/retriever/config/` 为基准解析相对路径。为密钥和证书指定绝对路径，可确保从任意目录验证配置时都能用到相同的文件。服务不会继承终端的环境变量。服务具有 `CAP_NET_BIND_SERVICE` 权限，可以绑定低于 1024 的端口。

通常，安装程序会在安装或更新时清空验证进程的环境变量，并在各实例的工作目录中验证配置。如果检测到自定义的 systemd 环境设置、服务的 drop-in 目录或 `/etc/conf.d/` 中的 OpenRC 配置文件，安装程序会发出警告并使用调用者的环境验证配置。安装程序不会自动加载服务的环境变量文件。

如果 YAML 文件包含 `${NAME}` 形式的变量替换，请向安装程序传入服务将使用的同一组值。请注意，`sudo` 可能会过滤这些变量。如果多个实例需要为同一变量设置不同的值，请为每个实例单独准备限制访问权限的配置文件，直接写入相应的值。

## 多个实例

每个额外的实例都需要单独的配置文件（如 `/etc/retriever/office.yaml`）和不同的端口。实例名必须以 ASCII 字母或数字开头，其余字符还可包含 `-` 和 `_`。`config` 是保留名称。

```sh
sudo retr install --instance office
sudo retr status --instance office
sudo retr logs --instance office
sudo retr restart --instance office
```

在 systemd 上，服务名为 `retriever@office.service`，在 OpenRC 上则为 `retriever.office`。工作目录为 `/var/lib/retriever/office/`。所有实例都以同一用户身份运行。若要将各实例的密钥等敏感信息分开管理，请隔离实例，例如将它们部署到不同的容器中。

## 更新与卸载

```sh
retr update --check
sudo retr update
```

`update` 命令替换所有实例共用的二进制文件。卸载也会影响所有实例。若需更新某个实例的服务定义，请为该实例重新执行 `install`。

更新时，安装程序会用新的二进制文件验证所有运行中服务的配置，再以原子操作替换旧的二进制文件，并且只重启正在运行的服务。重启后，安装程序会立即检查服务状态。如果发现有服务未运行，安装程序会恢复上一个版本的二进制文件，并尝试用它重启这些服务。

### 检查稳定版

`retr update --check` 只检查版本，不下载软件包、不替换文件，也不重启服务。`retr tui` 中的更新项会先检查版本，再请求确认更新全部实例。执行 `sudo retr update` 即表示确认。常规更新跳过相同或更早的版本。如果确认后版本发生变化，需要重新检查。通过本地通道检测到正在限时试用的实例时，安装将停止。

检查需要 GitHub 或镜像。安装需要 `PATH` 中的 Cosign 3 以及对 Sigstore 的访问。程序会验证 SHA-256、二进制文件签名和发行标签，在锁定后再次核对已安装版本。下载在停止服务之前完成。路由设置依次来自 `-c`、`RETR_CONFIG` 或已安装的 `/etc/retriever/config.yaml`。例如 `sudo retr update --check -c /etc/retriever/office.yaml` 选择 office 的路由，所有实例仍共用一个二进制文件。密钥相对路径以当前工作目录为准。

`retr run` 在启动一分钟后及此后每天使用启动配置检查一次。发现新版本时，日志（包括容器日志）、Telegram 主菜单和本地网页面板会显示版本号。Telegram 和 Hub 不执行安装。Docker 或 Kubernetes 按常规流程替换容器并保留卷。发布通知不代表镜像标签 `latest` 已经更新。

### 选择更新来源

`update` 需要 util-linux 或 BusyBox 提供的 `flock`。更新或回滚过程中再次执行 `update` 会报错。安装程序退出时会自动释放锁。

未配置 `updates.mirror` 时，默认来源为 GitHub 上的最新稳定版。从 0.8.0 开始，可以选择以下两种其他来源之一。更新旧版本时，可以下载并验证 0.8.0 或更高版本的 `install.sh`，然后将相同参数传给 `sudo sh install.sh update`。

离线更新时，请使用与本机架构匹配且来源可信的本地二进制文件。以下 amd64 示例假设已验证文件的真实性。使用 `--from` 时，安装程序会跳过校验和文件与签名的下载。它只复制普通文件，拒绝符号链接。即使所有实例都已停止，也会以服务用户身份运行版本检查。

使用 `--from` 或 `--mirror` 时，请先核对所选版本。Linux CLI 安装脚本不会将其与已安装的版本比较，因此也可能安装较旧的版本。

```sh
sudo retr update --from ./retriever-linux-amd64
```

`--mirror` 需要指定以 `vX.Y.Z` 结尾的 HTTPS 版本目录地址。静态文件服务器和 [GitHub Releases 镜像](sources.md) 都支持这种路径。目录中需要提供 `SHA256SUMS` 和对应架构的二进制文件。如果安装了 Cosign，还需要提供 `<二进制文件名>.sigstore.json`。安装程序会比对二进制文件版本与目录中的版本标签，验签时仍使用 GitHub 上的 Retriever 发布工作流身份。无需向 GitHub 查询最新版本。

```sh
sudo retr update --mirror https://mirror.example.org/nikoano/retriever/releases/download/v0.15.1
```

如果镜像需要认证，请在命令后添加 `--netrc-file /root/retriever.netrc`。使用权限为 `0600` 的专用文件，内容为 `machine mirror.example.org login reader password REPLACE_WITH_PASSWORD`。请替换域名和密码。启用该选项时，镜像必须直接提供文件，不能重定向。

也可以通过最新版本的安装脚本进行更新。

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- update
```

### 卸载

```sh
sudo retr uninstall
```

卸载无需联网。`uninstall` 命令会移除服务、二进制文件和指向它的短名称符号链接。用户账户、配置和工作目录（包括密钥和缓存文件）都会保留，以便日后重新安装。

如需**彻底卸载**，请用 `sudo retr uninstall --purge` 代替常规的 `uninstall` 命令。该命令还会删除系统用户、已注册实例的 YAML 文件及其工作目录中的全部内容。其他目录中的文件不受影响。

也可以通过最新版本的安装脚本执行常规卸载。

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- uninstall
```
