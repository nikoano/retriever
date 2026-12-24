# Building Retriever locally for Android and Windows

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

The commands run from the repository root. Packaging requires Docker with BuildKit and x86-64 Linux containers. The files appear in `dist` on the machine that runs the command.

## Android

The Docker build runs Gradle, the Android SDK and the NDK inside the container. No host installation of these tools is required. GitHub Actions builds the APK on its own runner. Tagged releases can use a persistent signing key from repository secrets.

### Persistent key

In-place updates require the same signing key. If a previous APK used a persistent key, subsequent builds need the original keystore and passwords. Switching from a temporary to a persistent key requires [reinstallation, which deletes local profiles](../android/README.en.md#installation-and-updates).

For the first release, the [generator](new_keystore.py) creates a key and a random password. It requires Python 3 and the JDK’s `keytool` in `JAVA_HOME` or `PATH`. On Windows with the Python launcher, the command is `py packaging/new_keystore.py`.

```sh
python3 packaging/new_keystore.py
```

The generator creates two files for all subsequent builds.

- `packaging/retriever.p12` is a PKCS12 keystore containing the private key.
- `packaging/android.env` contains the key alias `ANDROID_KEY_ALIAS=retriever` and the passwords `ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_PASSWORD`. Both passwords are the same for this keystore.

**Both files need a secure backup outside the repository.** Git ignores both files. If either file already exists, the generator stops without overwriting it. A missing file requires the original backup.

The same pair works for [direct Gradle builds](../android/README.en.md#build). Updates between local builds and GitHub releases require the same key in [GitHub Actions secrets](../android/README.en.md#persistent-key-for-github-actions).

### Building the APK

```sh
docker build -f packaging/retriever-android.dockerfile --output type=local,dest=dist/android .
```

The [Dockerfile](retriever-android.dockerfile) produces a single `dist/android/<version>/retriever-android.apk` for ARM64 and x86-64. Its version comes from the root [Cargo.toml](../Cargo.toml).

Docker sends the signing files to the builder, so remote builds require a trusted host. The files are mounted only during [signing](sign-android.sh) and are excluded from the export. An incomplete pair or an incorrect password fails the build. With both files absent, the build uses a temporary key.

Docker still supports the earlier `android.env` format without a separate `.p12` file. It stores the keystore on a single `ANDROID_KEYSTORE_BASE64` line alongside the other three settings. Supplying both `retriever.p12` and `ANDROID_KEYSTORE_BASE64` fails the build. Each line contains an unquoted `NAME=value`. This file contains the private key and needs the same protection as the keystore.

## Windows

```sh
docker build -f packaging/retriever-windows.dockerfile --output type=local,dest=dist/windows .
```

The [Dockerfile](retriever-windows.dockerfile) produces two files in `dist/windows/<version>/`. The version comes from [desktop/Cargo.toml](../desktop/Cargo.toml).

- `retriever-desktop-windows-amd64-portable.exe` is the portable client.
- `retriever-desktop-windows-amd64.msi` is the per-user installer.

Cross-compilation uses MinGW and the Windows SDK shader compiler under Wine. The installer uses wixl and msitools with the [WiX template](../desktop/packaging/windows.wxs). It keeps the four Retriever dialogs. Additional WixUI_Common dialogs are available only when building on Windows.
