# Retriever · iOS & iPadOS

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

客户端支持运行 iOS 或 iPadOS 16 及以上版本的 iPhone 和 iPad。界面使用 SwiftUI，[Packet Tunnel](https://developer.apple.com/documentation/networkextension/nepackettunnelprovider) 扩展将 IP 数据包交给[共享 Rust 核心](../docs/zh-CN/tun.md)。安装到设备需要签名。GitHub Releases 不提供 IPA。

在“更新”中可手动或每天检查 GitHub Releases。VPN 和代理关闭时使用当前配置，无配置时直连。应用仅显示可用版本号。安装需要通过现有分发渠道获取已签名的构建。

编辑配置时会显示会议链接和 Hub 令牌。

## 连接

1. 在[桌面端](../desktop/README.zh-CN.md)显示出口二维码。在应用中点击“添加连接”。可使用受支持设备的相机、含一个二维码的图片、最大 4 MiB 的文件，或粘贴文本。支持 `retriever://`、`vless://`、`socks5://` 和包含 `upstreams` 的 YAML。
2. 核对地址并选择一个兼容出口。仅导入所选连接的字段，监听器、规则和管理设置保留在原设备上。一次最多可导入 128 个候选出口，最多可保存 128 个配置。SSH 需要未加密的 `privateKeyContent` 和已验证的 `serverHostKey`。VPS 上只需启用 TCP 转发的 OpenSSH。
3. 保存配置。“检查出口”会通过该出口向 `https://registry-1.docker.io/v2/` 发送 HTTPS 请求。首次连接时允许添加 VPN 配置。连接状态表示隧道运行情况，计数器显示本次连接的出口流量。
4. 如需自动连接，请在启动前打开“按需连接”。首次连接后，即使应用已关闭，系统规则仍然有效。在 Retriever 中点击“断开”可关闭该规则。请先断开连接，再切换或编辑配置。

## 流量和数据

- VPN 通过单个远程出口传输 IPv4 和 IPv6 流量。启用 `includeAllNetworks`，关闭本地网络排除选项。[iOS 系统例外](https://developer.apple.com/documentation/networkextension/nevpnprotocol/includeallnetworks)仍然适用。按需连接无法保证在 VPN 停止时阻断流量。
- 隧道的系统 DNS 地址通过出口使用 DoH。访问其他解析器的流量遵循常规隧道路由。UDP（包括 QUIC）要求支持 UDP ASSOCIATE 的 SOCKS5 且未配置 [`httpsRelay`](../docs/zh-CN/configuration.md#httpsrelay)。如果第一台服务器的 IP 发生变化，请断开后再次连接。“重新连接”重置连接状态并保留固定的 IP。
- 使用 [turnRelay](../docs/zh-CN/configuration.md#turnrelay) 时请核对平台或 TURN 地址以及接收端地址。可在配置设置中手动替换会议邀请链接，应用按新链接确定平台，不允许为空。可以保存会议配置，但连接需要本版本未内置的平台适配器。静态 TURN 可用。含 `caFile` 的配置无法导入。通过 SOCKS5 转发 UDP 需要在接收端设置 `protocol: socks5`。
- 本地代理模式下，设备上的应用可免密使用 `127.0.0.1:7890` 的 SOCKS5 和 HTTP CONNECT。应用进入后台时代理会停止。
- [Hub](../docs/zh-CN/management.md) 默认关闭。手动输入 HTTPS 地址和单独的令牌。Agent 以 `monitor` 角色通过所选出口发送汇总数据。清空两个字段即可关闭。
- 链接和二维码含有密钥。配置保存在应用的专用钥匙串组中，仅设备解锁时可用。共享组只保存所选 VPN 连接的副本，首次解锁后可用。两项数据均绑定到本机。`providerConfiguration` 只包含配置的 UUID。停止后仍可从 iOS 设置手动连接。编辑或删除配置、切换配置或启动本地代理时，将移除 Retriever 的系统 VPN 配置及其共享副本。

## 构建和签名

在 Mac 上使用 Xcode 26 或更高版本和 [rust-toolchain.toml](../rust-toolchain.toml) 指定的 Rust 工具链。在仓库根目录执行以下命令进行无签名构建，或在分支上手动运行 `build.yml` 并启用 `build_ios`。选择发布标签还会触发正常的发布流程。

```sh
rustup target add aarch64-apple-ios
cargo test --locked -p retriever-ios --lib
xcodebuild -project ios/Retriever.xcodeproj -scheme Retriever -configuration Release \
  -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build
```

模拟器还需执行 `rustup target add aarch64-apple-ios-sim x86_64-apple-ios`。[Xcode 脚本](build-rust.sh)会为所选架构构建库。请在真机上测试 VPN。

1. 打开 [Retriever.xcodeproj](Retriever.xcodeproj)。在 [Retriever.xcconfig](Retriever.xcconfig) 中设置自己的 `RETRIEVER_APP_ID`。为 Retriever 和 RetrieverTunnel 选择同一开发团队。扩展使用 `.tunnel` 后缀。
2. 两个 App ID 都需要支持 `packet-tunnel-provider` 的 Network Extensions 和共享钥匙串组 `$(AppIdentifierPrefix)$(RETRIEVER_APP_ID).vpn`。对照两个描述文件检查[权限](Shared/Retriever.entitlements)。参阅 [TN3120](https://developer.apple.com/documentation/technotes/tn3120-expected-use-cases-for-network-extension-packet-tunnel-providers) 和 [TN3134](https://developer.apple.com/documentation/technotes/tn3134-network-extension-provider-deployment)。
3. 归档 Retriever 方案。使用 Xcode 和 Python 3 在本地检查应用及扩展的签名、证书、描述文件和钥匙串组。

```sh
bash ios/verify-signing.sh /path/to/Retriever.xcarchive/Products/Applications/Retriever.app
```

脚本不检查证书撤销情况、具体设备的安装资格或 App Store 审核结果。分发前请在 iPhone 和 iPad 上检查权限、二维码导入、唤醒、Wi-Fi 和蜂窝网络切换、DNS、TCP、UDP、服务器中断、停止和重启设备后的重新连接。
