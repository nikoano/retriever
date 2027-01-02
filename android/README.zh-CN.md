# Retriever Android

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

支持 Android 10 及以上版本、ARM64 和 x86-64。Kotlin 应用将 Android VpnService 的数据包交给[共享 Rust 核心](../docs/zh-CN/tun.md)。

<details>
<summary><strong>Android 界面截图 · 本地代理与 VPN 应用选择</strong></summary>

<p align="center">
	<a href="../assets/screenshots/zh-CN/android-home.webp"><img src="../assets/screenshots/zh-CN/android-home.webp" width="240" alt="Android 本地代理的运行状态与会话流量"></a>
	<a href="../assets/screenshots/zh-CN/android-apps.webp"><img src="../assets/screenshots/zh-CN/android-apps.webp" width="240" alt="选择使用 VPN 路由的 Android 应用"></a>
</p>

</details>

**输入时显示机密信息。** 包括链接、Hub 令牌和更新镜像密码。

## 安装与更新

在“更新”中可手动检查 GitHub Releases，或在应用打开且未连接时每天检查一次。自动检查可关闭。自动模式优先使用当前配置，无配置时直连。“仅使用配置”禁止直连回退。使用 Retriever 镜像时填写 HTTPS 根地址及可选凭据。检查使用已保存的设置。

确认后下载对应版本的 APK。应用在打开系统安装程序前验证 SHA-256、包名、版本及签名证书。Android 可能要求允许 Retriever 安装应用。签名不匹配时会取消安装，保留原应用和配置。

从 1.0.0 版起，[GitHub Releases](https://github.com/nikoano/retriever/releases) 的 **Assets** 区域中的 `retriever-android.apk` 同时支持 `arm64-v8a` 和 `x86_64`。[使用 Cosign 验证](../SECURITY.zh-CN.md#验证发布版本)时，参数为目标版本的标签和 `asset=retriever-android.apk`。

**如果发布说明标明使用临时密钥，下次安装需要先卸载旧版本。** 更新时，[Android 会比较签名证书](https://developer.android.com/studio/publish/app-signing#considerations)。更换密钥时，即使是从临时密钥切换为固定密钥，也需要卸载旧版本。卸载会清除本地配置，因此卸载前需要将原始连接链接、设置和 Hub 令牌另行备份到安全位置。

在 [GitHub Actions](https://github.com/nikoano/retriever/actions/workflows/build.yml) 中，成功运行的 **Artifacts** 区域包含 `retriever-android` 压缩包。分支和拉取请求每次构建均使用新的临时密钥，手动触发的分支构建也是如此。

## 连接

编辑配置前请断开 VPN 或停止本地代理。导入文件不能超过 4 MiB，最多包含 128 个兼容上游。

1. 在 [Desktop](../desktop/README.zh-CN.md) 显示上游二维码，在手机上点击“添加连接”并扫码。也可打开图片、粘贴链接或打开 YAML。支持 `retriever://`、`socks5://` 和 `vless://`。
2. 确认地址后保存。从 YAML 的 `upstreams` 中选择一个兼容上游。监听器、管理权限等设置不会导入。SSH 需要内嵌未加密的密钥和 `serverHostKey`。服务器只需允许 TCP 转发的标准 OpenSSH。
3. “测试上游”通过服务器发送请求。点击“连接”并确认系统授权。VPN 状态表示本地接口已启动。上游流量统计在切换网络后重新开始。
4. 可以在 Android 设置中开启“始终连接 VPN”以自动启动。切换网络时服务保留 TUN 并重新解析服务器地址。如需在服务停止时阻止连接，请使用 Android 系统设置。

强制终止进程后，Android 可能不会自动恢复 VPN。请在系统设置中检查连接状态。如果未恢复，请关闭并重新启用“始终连接 VPN”。若要防止流量直连，请启用“阻止不使用 VPN 的连接”。

在配置设置中关闭 VPN 后，可仅运行 `127.0.0.1:7890` 上的 SOCKS5 和 HTTP CONNECT 代理。本机所有应用均无需密码即可使用。切换到代理模式前请关闭“始终连接 VPN”。

## 路由与数据

- 默认除 Retriever 自身外的所有流量均通过 VPN。可按应用、域名及其子域、IP 或 CIDR 包含或排除流量，匹配任意一项即可。共用 UID 的应用使用相同路由。无法识别应用且地址未匹配时流量保留在 VPN 中。
- 已选应用被卸载时会显示警告。如果所有已选应用都不可用且没有目标规则，本次连接将使用全隧道。已保存的规则不会被改写。
- 启用应用规则时，发往隧道系统 DNS 地址的查询默认通过 VPN，除非域名规则指定了其他路径。应用列表仅显示可通过 Android 启动器看到的应用。
- 端口 53 的 DNS 使用 DoH。应用自己的加密 DNS 可能隐藏域名。SSH、HTTP(S) 和 VLESS 不传输普通 UDP（包括 QUIC）。设置 [`httpsRelay`](../docs/zh-CN/configuration.md#httpsrelay) 的 SOCKS5 也只支持 TCP。导入时请确认两台服务器的地址。
- 使用 [turnRelay](../docs/zh-CN/configuration.md#turnrelay) 时请核对平台或 TURN 地址以及接收端地址。可在配置设置中手动替换会议邀请链接，应用按新链接确定平台，不允许为空。可以保存会议配置，但连接需要本版本未内置的平台适配器。静态 TURN 可用。含 `caFile` 的配置无法导入。通过 SOCKS5 转发 UDP 需要在接收端设置 `protocol: socks5`。
- 链接、文件和二维码含有敏感信息。配置由 Android Keystore 中的密钥加密。如需使用 [Hub](../docs/zh-CN/management.md)，请在手机上输入 HTTPS 地址和令牌。Agent 仅使用 `monitor` 权限，通过所选上游发送报告。清空两个字段即可停用。

配置保存在 `noBackupFilesDir` 中。在 Android 12 及以上版本中，[传输规则](src/main/res/xml/data_extraction_rules.xml)明确将应用数据排除在云备份和设备迁移之外。更换手机前，请安全保存原始链接或二维码。Hub 令牌需单独输入。

## 构建

[使用 Docker 构建 APK 并生成固定签名密钥](../packaging/README.zh-CN.md#android)的命令在仓库根目录中运行。

本地构建在 `android` 目录下运行，使用 `rust-toolchain.toml` 指定的 Rust、JDK 21、Gradle 9.6.1、SDK 35、Build Tools 36.0.0 和 NDK r28c。`ANDROID_HOME` 和 `ANDROID_NDK_HOME` 分别指定 SDK 和 NDK 的路径。

```sh
rustup target add aarch64-linux-android x86_64-linux-android
gradle --no-daemon assembleDebug
```

`assembleDebug` 生成带调试签名的 `build/outputs/apk/debug/retriever-debug.apk`。参数 `-Pabis=arm64-v8a` 可限定为单一架构。应用版本来自根目录的 [Cargo.toml](../Cargo.toml)。

如果 `packaging/` 中有[两个签名文件](../packaging/README.zh-CN.md#固定签名密钥)，在 `android` 目录下运行 `gradle --no-daemon assembleRelease` 会生成已签名的 `build/outputs/apk/release/retriever-release.apk`。签名文件不完整时构建失败。若两个文件均不存在或仅提供 Docker 的旧版 `android.env`，则生成 `build/outputs/apk/release/retriever-release-unsigned.apk`。安装到设备前需要签名。

### GitHub Actions 固定签名密钥

构建 `vX.Y.Z` 标签时，如果四项机密均已配置，[工作流](../.github/workflows/build.yml)会使用固定密钥签署 APK。如果四项机密均未设置，则生成一次性密钥。机密不全或签名错误会阻止发布。

如果要覆盖安装本地构建的版本，GitHub Actions 需要使用相同的签名密钥。以下命令在仓库根目录运行，在用户主目录中保存 `packaging/retriever.p12` 的 Base64 副本。对于已有的 JKS 密钥库，使用其本身的内容、别名和密码。

```sh
umask 077
base64 < packaging/retriever.p12 | tr -d '\r\n' > "$HOME/retriever.p12.b64"
```

仓库的 [Settings → Secrets and variables → Actions → New repository secret](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets#creating-secrets-for-a-repository) 页面中，每个值对应一项机密。

| 机密 | 值 |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | `$HOME/retriever.p12.b64` 的单行内容 |
| `ANDROID_KEYSTORE_PASSWORD` | 密钥库密码 |
| `ANDROID_KEY_ALIAS` | 密钥别名，生成脚本使用 `retriever` |
| `ANDROID_KEY_PASSWORD` | 私钥密码 |

使用本地生成的密钥时，后三项取自 `packaging/android.env`。Base64 文件含有私钥，需要与原密钥库同等的保护。
