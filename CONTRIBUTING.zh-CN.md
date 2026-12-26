# 参与 Retriever 开发

[English](CONTRIBUTING.en.md) · [Русский](CONTRIBUTING.md) · [简体中文](CONTRIBUTING.zh-CN.md)

## 准备工作

在 Linux 上构建需要 Rust、C 编译器和 CMake。仓库在 [rust-toolchain.toml](rust-toolchain.toml) 中固定了 Rust 1.100.1，并指定安装 `rustfmt` 和 `clippy`。常规测试使用 `ssh-keygen` 生成 SSH 密钥，使用 `openssl` 测试 TLS 密钥加载。首次构建时，Cargo 会从 crates.io 下载依赖，并从 GitHub 拉取 [russh 的指定提交](docs/zh-CN/ssh.md#ssh-库版本)。

所有命令均在仓库根目录下执行。

## 在哪里修改代码

- `src/main.rs` 处理命令行参数并启动服务。`src/config.rs` 负责合并并验证 YAML、环境变量和命令行选项中的配置。
- `src/proxy.rs` 处理入站连接和 TLS，`src/net.rs` 选择出站连接。SSH 客户端、服务器和连接池位于 `src/ssh/`。
- `src/mirror.rs` 处理镜像服务的身份验证和下载。OCI 路由位于 `src/oci.rs`，其他源的路由和元数据处理逻辑位于 `src/packages/`。磁盘缓存由 `src/cache.rs` 实现。
- `install.sh` 用于安装 Retriever 和管理服务。构建时 `src/service.rs` 会将该脚本嵌入二进制文件，因此修改脚本后，需要重新构建才能通过 CLI 测试改动。

修复问题时，建议添加能在修复前复现问题的测试。单元测试与实现放在一起。代理和镜像服务的集成测试分别位于 `tests/proxy.rs` 和 `tests/gateway.rs`。

修改配置项时，请核对[配置指南](docs/zh-CN/configuration.md)以及受影响的[示例](examples/configs/README.zh-CN.md)中的 YAML 和 `.env` 两种写法。示例中的敏感值使用环境变量占位符。行为变更应同步记录在三种语言的[更新日志](CHANGELOG.zh-CN.md)中。GitHub Actions 使用俄语版 `CHANGELOG.md` 生成发行说明。

## GitHub Actions

[构建工作流](.github/workflows/build.yml)检查代码格式，运行 ShellCheck，并测试安装和发布脚本。amd64 和 arm64 运行器都会运行 Clippy、Cargo 测试和使用 Pebble 的本地 ACME 测试，然后构建使用 musl 的二进制文件。CI 在两种架构上分别构建镜像，并使用 Compose 和 Kubernetes 示例中的八种配置[运行该镜像](tests/deploy.py)。对于镜像服务，CI 会检查提供密码和不提供密码时 `/v2/` 的响应。对于 SmartDNS，CI 会发送 DoT 和 DoH 请求并验证存储卷的写入。检查使用临时证书，无需访问集群。amd64 运行器还会核对 `examples/configs` 中的 YAML 和 ENV 配置对。要在 Linux 上复现构建过程，请参阅[构建镜像](docs/zh-CN/deploy.md#构建镜像)。

CI 使用 `cargo audit` 对照 RustSec 数据库检查 `Cargo.lock`，使用 `cargo deny --locked check licenses` 按照 [deny.toml](deny.toml) 检查依赖项的许可证。这两项检查还会每周运行一次。已知漏洞会阻止发布，停止维护的依赖项会在日志中产生警告。Dependabot 每周检查 Cargo 依赖和 GitHub Actions 的更新。

## 本地检查

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

安装 [cargo-audit](https://github.com/rustsec/rustsec/tree/main/cargo-audit) 和 [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) 后，可在本地检查依赖项。

```sh
cargo audit
cargo deny --locked check licenses
```

提交变更说明时，请写明行为有哪些变化、如何复现以及哪些检查已经通过。如有未执行的检查，请说明原因。

### 配置示例

[示例检查脚本](tests/config_examples.py)需要 Python 3、PyYAML、`ssh-keygen`、`openssl`、`sh`、`bash` 和 `docker compose`。脚本会生成临时密钥和证书，执行 `retriever check`，再将各 YAML 文件与 sh、Bash 和 Compose 读取的对应 `.env` 文件进行比较。此过程不会启动服务或容器。因为两种 shell 都会执行 `.env` 文件的内容，请只检查可信示例。

```sh
cargo build --release --locked
python3 tests/config_examples.py --binary target/release/retriever
```

### 发布流程检查

```sh
python3 tests/release.py
```

[发布测试](tests/release.py)使用本地模拟的 Git、GitHub CLI、Docker 和 Cosign 检查标签创建、工作流触发、发布说明、发布文件、`latest` 的版本选择及失败后的重试。

### 发布新版本

所选分支的 `Cargo.toml` 中应有 `X.Y.Z` 形式的版本号，并且 `CHANGELOG.md` 中恰好有一个内容非空的 `## X.Y.Z` 章节。工作流会自动创建 GitHub Release。

1. 打开 [Actions → Release](https://github.com/nikoano/retriever/actions/workflows/release.yml)，点击 **Run workflow**，选择分支并确认。工作流文件进入默认分支后，页面上才会出现该按钮。
2. 任务会在启动时选定的提交上创建 `vX.Y.Z` 标签。**Summary** 中的链接指向另一次基于标签的工作流运行，可在其中查看测试、签名和发布结果。
3. 若发布中断，可以在同一提交上重试。如果标签已指向其他提交，任务会停止，原标签保持不变。发布下一版本时，需要更新版本号和更新日志。

推送已有的本地标签（`git push origin vX.Y.Z`）也会触发发布。这两种方式使用[同一个标签构建工作流](.github/workflows/build.yml)和[相同的签名验证方法](SECURITY.zh-CN.md#验证发布版本)。

### 安装脚本

使用 ShellCheck 静态检查以下脚本。

```sh
shellcheck install.sh tests/install.sh .github/release.sh
```

[安装脚本测试](tests/install.sh)独立于 Cargo 运行。它需要 root 权限、`chroot` 和静态编译的 BusyBox（`busybox-static`）。没有 root 权限时，脚本会以状态码 77 退出。建议在一次性虚拟机中运行需要提权的测试。

```sh
sudo sh tests/install.sh
```

该测试会在临时 `chroot` 中检查安装、更新、回滚和卸载，模拟文件下载、用户管理及 systemd 和 OpenRC 命令。真实服务的行为需要单独验证。

### ACME

默认情况下，`cargo test` 会跳过[证书签发和续期测试](docs/zh-CN/configuration.md#本地测试-acme)。此项测试要求 `PATH` 中有 `pebble`、`openssl` 和 `curl`，并使用本地证书颁发机构，无需公共域名或 root 权限。

```sh
cargo test --locked --bin retriever proxy::acme_test::issue_restart_renew -- --ignored --nocapture
```

### 负载测试

[本地负载测试](tests/load.zh-CN.md)提供快速检查和完整测试，涵盖 HTTP CONNECT、SSH 和预先填充的 OCI 缓存。[元数据内存用量测量](docs/zh-CN/load-test.md#重写元数据时的内存占用)会单独访问公共仓库。
