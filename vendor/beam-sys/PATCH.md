# beam-sys 1.0.2

[Upstream · 8a2edf8](https://github.com/DemirSe/beam/tree/8a2edf8e4f78e95898f124825fb8ff6810e5e810/crates/beam-sys) · [MIT](LICENSE)

**Русский.** Исходная версия отклоняет macOS и iOS во время компиляции. Сохранены версии и код Linux и Windows. Манифест содержит явные значения полей исходного workspace и зависимость libc для macOS и iOS. В src/lib.rs разрешены обе платформы, а src/macos.rs добавляет две функции настройки TCP keepalive, необходимые клиенту beam-core. Серверный путь Linux не используется на платформах Apple. При обновлении нужно сверить исходники с закреплённой ревизией и удалить локальный патч, когда обе платформы будут поддерживаться в upstream.

**English.** The pinned release rejects macOS and iOS at compile time. Linux and Windows code is unchanged. The manifest expands the original workspace fields and adds libc on macOS and iOS. The platform guard in src/lib.rs allows both platforms and src/macos.rs provides the two TCP keepalive functions that the beam-core client needs. The Linux server path is unused on Apple platforms. Compare with the pinned revision on updates and remove this patch once upstream supports both platforms.

**简体中文。** 上游版本在编译时拒绝 macOS 和 iOS，Linux 和 Windows 的实现保持不变。清单展开原工作区字段并添加 macOS 和 iOS 的 libc 依赖。src/lib.rs 允许两个平台编译，src/macos.rs 实现 beam-core 客户端所需的两个 TCP 保活函数。Apple 平台不使用 Linux 服务端路径。升级时应与固定版本对照，上游支持两个平台后移除此补丁。
