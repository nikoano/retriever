# 在本地构建 Retriever Android 和 Windows 版本

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

以下命令在仓库根目录中运行。构建需要启用 BuildKit 的 Docker 和 x86-64 Linux 容器。生成的文件位于运行命令的计算机上的 `dist` 目录中。

## Android

Docker 在容器中运行 Gradle、Android SDK 和 NDK，主机上无需安装这些工具。GitHub Actions 在自己的运行器上构建 APK。标签发布可以使用仓库机密中的固定签名密钥。

### 固定签名密钥

覆盖安装需要使用同一签名密钥。如果此前的 APK 已使用固定密钥签名，后续构建需要沿用原来的密钥库和密码。从临时密钥改为固定密钥时，需要[卸载后重新安装，原有的本地配置会被清除](../android/README.zh-CN.md#安装与更新)。

首次发布时，[生成脚本](new_keystore.py)会创建密钥和随机密码。运行脚本需要 Python 3，并通过 `JAVA_HOME` 或 `PATH` 找到 JDK 的 `keytool`。Windows 上使用 Python 启动器时，命令为 `py packaging/new_keystore.py`。

```sh
python3 packaging/new_keystore.py
```

脚本为后续构建生成两个文件。

- `packaging/retriever.p12` 是包含私钥的 PKCS12 密钥库。
- `packaging/android.env` 保存密钥别名 `ANDROID_KEY_ALIAS=retriever` 和密码 `ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_PASSWORD`。此密钥库的两个密码相同。

**两个文件均需在仓库外安全备份。** Git 会忽略这两个文件。如果其中任一文件已经存在，脚本会停止且不会覆盖原文件。丢失文件时需要从原始备份恢复。

这两个文件也适用于[直接使用 Gradle 构建](../android/README.zh-CN.md#构建)。本地构建与 GitHub 发布版本之间的覆盖安装需要在 [GitHub Actions 机密](../android/README.zh-CN.md#github-actions-固定签名密钥)中配置同一密钥。

### 构建 APK

```sh
docker build -f packaging/retriever-android.dockerfile --output type=local,dest=dist/android .
```

[Dockerfile](retriever-android.dockerfile) 生成一个同时支持 ARM64 和 x86-64 的 `dist/android/<版本>/retriever-android.apk`。版本来自根目录的 [Cargo.toml](../Cargo.toml)。

Docker 会将签名文件发送给构建器，因此远程构建需要可信的主机。文件仅在[签名阶段](sign-android.sh)挂载，不会写入导出目录。文件不全或密码错误会导致构建失败。两个文件都不存在时，构建使用临时密钥。

Docker 仍支持不含独立 `.p12` 文件的旧版 `android.env` 格式。密钥库以单行 `ANDROID_KEYSTORE_BASE64` 保存，其余三个参数保持不变。同时提供 `retriever.p12` 与 `ANDROID_KEYSTORE_BASE64` 会导致构建失败。每行采用不带引号的 `名称=值` 格式。此文件包含私钥，需要与密钥库同等的保护。

## Windows

```sh
docker build -f packaging/retriever-windows.dockerfile --output type=local,dest=dist/windows .
```

[Dockerfile](retriever-windows.dockerfile) 在 `dist/windows/<版本>/` 中生成两个文件。版本来自 [desktop/Cargo.toml](../desktop/Cargo.toml)。

- `retriever-desktop-windows-amd64-portable.exe` 是便携版客户端。
- `retriever-desktop-windows-amd64.msi` 为当前用户安装客户端。

交叉编译使用 MinGW，并在 Wine 下运行 Windows SDK 的着色器编译器。安装程序使用 wixl 和 msitools 根据 [WiX 模板](../desktop/packaging/windows.wxs)生成，保留 Retriever 的四个对话框。其他 WixUI_Common 对话框仅在 Windows 上构建时提供。
