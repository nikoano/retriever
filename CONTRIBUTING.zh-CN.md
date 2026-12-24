# 参与 Retriever 开发

[English](CONTRIBUTING.en.md) · [Русский](CONTRIBUTING.md) · [简体中文](CONTRIBUTING.zh-CN.md)

## 准备工作

在 Linux 上构建需要 Rust、C 编译器和 CMake。仓库在 [rust-toolchain.toml](rust-toolchain.toml) 中固定了 Rust 1.100.1，并指定安装 `rustfmt` 和 `clippy`。常规测试需要 `ssh-keygen` 和 `openssl`。在 Unix 上，[SSH 测试](tests/ssh_config.rs)还会启动独立的 `ssh-agent` 并通过 `ssh-add` 加载临时密钥。首次构建时，Cargo 会从 crates.io 下载依赖，并从 GitHub 拉取 [russh 的指定提交](docs/zh-CN/ssh.md#ssh-库版本)。

所有命令均在仓库根目录下执行。

## 在哪里修改代码
Cargo 工作区根目录包含 `retriever_core` 库（`src/lib.rs`）和 Linux CLI（`src/main.rs`）。`src/engine.rs` 可在不启用 Telegram 的情况下管理入口、出口、统计数据和临时配置。Cargo 默认构建服务器包。[桌面应用](desktop/README.zh-CN.md)单独构建。各平台依赖及打包命令见[工作流](.github/workflows/build.yml)。Rust 覆盖率任务统计服务器和共享库，桌面应用另有独立测试和 Linux amd64 上的 Xvfb 界面测试。

[Android](android/README.zh-CN.md#构建) 的 Kotlin 服务通过 `android/native` 中的 JNI 调用 Rust。[Mac VPN](desktop/README.zh-CN.md#构建-vpn-版本) 的系统扩展及激活代码位于 `desktop/apple`。启用 `build_macos` 将单独检查扩展。未提供描述文件时，DMG 不包含扩展。

[iOS 和 iPadOS](ios/README.zh-CN.md) 的 SwiftUI 应用和 VPN 扩展通过 [C 接口](ios/native/Retriever.h) 调用 `ios/native`。macOS 和 iOS 共用[数据包适配器](desktop/apple/src/device.rs)。iOS 与 Android 共用 [src/profile.rs](src/profile.rs) 中的移动端配置解析器。

```sh
cargo build --locked -p retriever-desktop
cargo test --locked -p retriever-desktop
cargo clippy --locked --workspace --all-targets -- -D warnings
```


- `src/main.rs` 处理命令行参数并启动服务。`src/config.rs` 负责合并并验证 YAML、环境变量和命令行选项中的配置。
- `src/proxy.rs` 处理入站连接和 TLS，`src/net.rs` 选择出站连接。SSH 客户端、服务器和连接池位于 `src/ssh/`。
- `src/mirror.rs` 处理共享镜像请求，`src/oci.rs` 和 `src/packages/` 选择公共源，`src/cache.rs` 管理磁盘缓存。独立源配置、凭据转发和发布逻辑位于 `src/mirror/`。
- `install.sh` 用于安装 Retriever 和管理服务。构建时 `src/service.rs` 会将该脚本嵌入二进制文件，因此修改脚本后，需要重新构建才能通过 CLI 测试改动。

修复问题时，建议添加能在修复前复现问题的测试。单元测试与实现放在一起。代理和镜像服务的集成测试分别位于 `tests/proxy.rs` 和 `tests/gateway.rs`。

修改配置项时，请核对[配置指南](docs/zh-CN/configuration.md)、[综合示例](examples/values.yaml)以及受影响的[场景](examples/configs/README.zh-CN.md)中的 YAML 和 `.env` 两种写法。示例中的敏感值使用环境变量占位符。行为变更应同步记录在三种语言的[更新日志](CHANGELOG.zh-CN.md)中。GitHub Actions 使用俄语版 `CHANGELOG.md` 生成发行说明。

## GitHub Actions

[构建工作流](.github/workflows/build.yml)检查代码格式，运行 ShellCheck，并测试安装和发布脚本。amd64 和 arm64 运行器都会运行 Clippy、Cargo 测试和使用 Pebble 的本地 ACME 测试，然后构建使用 musl 的二进制文件。CI 在两种架构上分别构建镜像，并使用 Compose 和 Kubernetes 示例中的八种配置[运行该镜像](tests/deploy.py)。对于镜像服务，CI 会检查提供密码和不提供密码时 `/v2/` 的响应。对于 SmartDNS，CI 会发送 DoT 和 DoH 请求并验证存储卷的写入。检查使用临时证书，无需访问集群。amd64 运行器还会核对 `examples/configs` 中的 YAML 和 ENV 配置对。要在 Linux 上复现构建过程，请参阅[构建镜像](docs/zh-CN/deploy.md#构建镜像)。

推送分支和提交拉取请求时会跳过 macOS 构建。如需测试两种 Mac 架构而不发布，请在分支上手动运行 [build.yml](https://github.com/nikoano/retriever/actions/workflows/build.yml) 并启用 `build_macos`。 单独的 `build_ios` 开关会运行桥接测试和 Clippy，并构建未签名的 ARM64 应用和扩展，不执行发布。

[覆盖率检查](tests/coverage.py)统计 `src` 中的 Rust 代码行，包括 CLI 子进程执行的代码。统计范围不含测试模块、依赖和标有 `#[ignore]` 的测试。Linux amd64 CI 要求行覆盖率至少为 85%。结果显示在任务摘要中，`rust-coverage` 构件包含 `lcov.info`。

```sh
rustup component add llvm-tools-preview
python3 -B tests/coverage.py --minimum 85
```

在 amd64 上，[浏览器测试](tests/browser.cjs)会用 Chromium 检查三种语言的面板和五个计算器。需要 Node.js 18+、OpenSSL 和仅含回环接口的独立网络命名空间。以下示例需要创建用户命名空间的权限。

```sh
cargo build --locked
tools=$(mktemp -d)
npm install --prefix "$tools" --no-save --ignore-scripts playwright-core@1.66.0
node "$tools/node_modules/playwright-core/cli.js" install chromium --only-shell
NODE_PATH="$tools/node_modules" unshare --net --map-root-user sh -ec '
    ip link set lo up
    node tests/browser.cjs target/debug/retriever
'
```

CI 使用 `cargo audit` 对照 RustSec 数据库检查 `Cargo.lock`，使用 `cargo deny --locked --workspace check licenses` 按照 [deny.toml](deny.toml) 检查依赖项的许可证。这两项检查还会每周运行一次。已知漏洞会阻止发布，停止维护的依赖项会在日志中产生警告。Dependabot 每周检查 Cargo 依赖和 GitHub Actions 的更新。

为兼容 Linux 的 GPUI 和 AccessKit，[本地 zbus](vendor/zbus) 基于 5.19.0 回移了 [RUSTSEC-2026-0724 修复](https://github.com/z-galaxy/zbus/pull/2251)。解析时忽略未知的 D-Bus 字段和标志位，仍拒绝字段代码 0。`cargo audit` 不会按注册表版本检查路径依赖。参见[消息头测试](desktop/tests/dbus.rs)。

## 本地检查

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -B tests/docs.py
```

核心测试使用临时密钥在回环地址上启动 TURN。独立的 [coturn 测试](tests/turn.py) 需要 Linux 网络命名空间、OpenSSL 和 coturn 的 `turnserver`。脚本检查 UDP、TCP、TLS、错误密钥拒绝和 TURN 重启后的恢复。

```sh
cargo build --locked
python3 -B tests/turn.py --binary target/debug/retriever
```

嵌入 `retriever_core` 的应用可以通过 `meeting::Provider::install` 为每个平台注册一次可信的 `meeting::Client`。适配器接收该平台的邀请链接和接收端地址，返回授权目标的临时 `meeting::Session` 或 `meeting::Error`。请勿在日志中写入外部响应和邀请链接。取消传入的 `ended` 信号即可结束会议。配置中不会保存会话地址或临时凭据。YAML 无法加载代码或指定凭据服务地址。

[集成测试](tests/meeting.rs)覆盖 TCP 和 UDP 转发、访问到期和会议结束，使用两种邀请的测试实现和回环网络中的 TURN 服务器。正式构建未包含这些测试实现。

```sh
cargo test --locked --test meeting
```

[文档检查脚本](tests/docs.py)需要 Python 3.11 或更高版本和 `markdown-it-py`。它会检查本地链接及目标语言、锚点、翻译、语言切换链接和代码示例，还会检查当前版本、每份更新日志的版本顺序、各节条目数及所链接的指南是否一致。仅修改 Markdown 文件时，CI 会运行[独立的文档检查](.github/workflows/docs.yml)。发布构建也会在发布前执行相同的检查。

安装 [cargo-audit](https://github.com/rustsec/rustsec/tree/main/cargo-audit) 和 [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) 后，可在本地检查依赖项。

```sh
cargo audit
cargo deny --locked --workspace check licenses
```

提交变更说明时，请写明行为有哪些变化、如何复现以及哪些检查已经通过。如有未执行的检查，请说明原因。

### 配置示例

[示例检查脚本](tests/config_examples.py)需要 Python 3、PyYAML、支持 Draft 2020-12 的 `jsonschema`、`ssh-keygen`、`openssl`、`sh`、`bash` 和 `docker compose`。脚本会生成临时密钥和证书，执行 `retriever check`，再将各 YAML 文件与 sh、Bash 和 Compose 读取的对应 `.env` 文件进行比较。此过程不会启动服务或容器。因为两种 shell 都会执行 `.env` 文件的内容，请只检查可信示例。

CI 使用系统 Python 及 `python3-yaml` 和 `python3-jsonschema` 软件包。脚本根据 `retriever generate-schema` 输出的[模式](docs/zh-CN/configuration.md#json-schema)验证 YAML。对于[综合示例](examples/values.yaml)，脚本会分别检查原始配置和启用可选配置块后的配置。可选配置行以 `#` 和一个空格开头，说明行以 `##` 开头。互斥选项请保留在嵌套注释中。

```sh
cargo build --release --locked
python3 tests/config_examples.py --binary target/release/retriever
```

### 独立源

在 Linux 上构建 CLI 后，可运行 OCI、npm 和其他仓库的测试。需要 Python 3.11 或更高版本、OpenSSL、npm、`unshare`、`ip` 以及创建用户和网络命名空间的权限。测试通过回环接口访问临时 HTTPS 服务器，无需真实仓库凭据，也不会向公共仓库发布内容。

```sh
unshare --net --map-root-user sh -ec '
    ip link set lo up
    python3 -B tests/registry.py --binary target/release/retriever
    python3 -B tests/npm_registry.py --binary target/release/retriever
    python3 -B tests/repositories.py --binary target/release/retriever
'
```

### 使用 Docker 构建 Windows 和 Android 安装包

[打包指南](packaging/README.zh-CN.md)介绍如何生成 Android 签名密钥以及导出 APK、便携版 EXE 和 MSI。

### 发布流程检查

```sh
python3 tests/release.py
```

[发布测试](tests/release.py)使用本地模拟的 Git、GitHub CLI、Docker 和 Cosign 检查标签创建、工作流触发、发布说明、发布文件、`latest` 的版本选择及失败后的重试。

### 发布新版本

创建标签前，请在所选分支的 `Cargo.toml` 和 `desktop/Cargo.toml` 中设置相同的版本号 `X.Y.Z`，并更新 `Cargo.lock` 和三种语言的更新日志。`CHANGELOG.md` 中应恰好有一个内容非空的 `## X.Y.Z` 章节。手动触发工作流时，工作流会在创建标签前核对两个版本号并检查此章节，随后自动创建 GitHub Release。

GitHub Releases 默认使用俄语更新日志。如需列出三种语言，请在手动运行 Release 时勾选 `multilingual_notes`。创建标签前，脚本会检查每份更新日志中是否恰好有一个对应版本的非空章节。文档链接指向该标签下的文件。已发布的说明不会更改。

1. 打开 [Actions → Release](https://github.com/nikoano/retriever/actions/workflows/release.yml)，点击 **Run workflow** 并选择分支。若需同时发布两种架构的 DMG，请勾选 **Собирать macOS (Intel и Apple Silicon)**（`build_macos`，默认关闭），然后确认运行。
2. 任务会在启动时选定的提交上创建 `vX.Y.Z` 标签。**Summary** 中的链接指向另一次基于标签的工作流运行，可在其中查看测试、签名和发布结果。
3. 若发布中断，请在同一提交上重试。若已创建草稿，请保留原来的 `build_macos` 设置。若标签指向其他提交，任务会停止。工作流不会覆盖已发布的文件。发布后如需更改平台列表，请发布新版本。

发布文件还包括同时支持 ARM64 和 x86-64 的 `retriever-android.apk`。应用版本来自根目录的 `Cargo.toml`。直接覆盖安装更新需要[固定的 Android 签名密钥](android/README.zh-CN.md#github-actions-固定签名密钥)。未设置任何签名机密时，工作流使用临时密钥并在发布说明中添加警告。机密不全或签名失败会阻止发布。

默认发布 8 个适用于 Linux 和 Windows 的桌面版安装包。启用 macOS 构建后共发布 10 个包，任一 Mac 架构构建失败都会阻止发布。

推送已有的本地标签（`git push origin vX.Y.Z`）会触发发布，发布版本不包含 macOS 软件包。这两种方式使用[同一个标签构建工作流](.github/workflows/build.yml)和[相同的签名验证方法](SECURITY.zh-CN.md#验证发布版本)。

### 安装脚本

使用 ShellCheck 静态检查以下脚本。

```sh
shellcheck install.sh tests/install.sh .github/release.sh desktop/packaging/*.sh
```

[安装脚本测试](tests/install.sh)独立于 Cargo 运行。它需要 root 权限、`chroot` 和静态编译的 BusyBox（`busybox-static`）。没有 root 权限时，脚本会以状态码 77 退出。建议在一次性虚拟机中运行需要提权的测试。

```sh
sudo sh tests/install.sh
```

该测试会在临时 `chroot` 中检查安装、更新、回滚和卸载，模拟文件下载、用户管理及 systemd 和 OpenRC 命令。真实服务的行为需要单独验证。将静态链接的 Linux 版 Retriever 二进制文件作为第一个参数传入，还可测试 CLI 实例管理、本地更新、模拟镜像更新以及带 `--purge` 的卸载。

### ACME

默认情况下，`cargo test` 会跳过[证书签发和续期测试](docs/zh-CN/configuration.md#本地测试-acme)。此项测试要求 `PATH` 中有 `pebble`、`openssl` 和 `curl`，并使用本地证书颁发机构，无需公共域名或 root 权限。

```sh
cargo test --locked --lib proxy::acme_test::issue_restart_renew -- --ignored --nocapture
```

### 负载测试

[本地负载测试](tests/load.zh-CN.md)提供快速检查和完整测试，涵盖 HTTP CONNECT、SSH 和预先填充的 OCI 缓存。[元数据内存用量测量](docs/zh-CN/load-test.md#重写元数据时的内存占用)会单独访问公共仓库。
