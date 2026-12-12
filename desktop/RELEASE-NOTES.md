## img 0.4.1 — 社区版

针对上传异常难以定位的补丁版本；保留 0.4 的图库、图片工具、同步与文章修复能力。

### 这个版本

- 针对 Obsidian / 编辑器上传失败但没有日志的反馈，CLI、桌面和 `img serve` 的每次上传尝试现在都会写入结构化日志。
- 日志记录时间、存储服务、目标主机、HTTP 状态或等价错误码、错误摘要、文件大小和类型，以及开始、重试、成功、失败、复用和预检失败阶段。
- 新增「设置 → 诊断与恢复 → 导出诊断包」，一次导出近期日志、应用版本、操作系统信息和脱敏后的设置摘要。
- 日志与诊断包不包含图片或文件内容、文件名、凭据、token、Authorization、请求正文、URL 路径或查询参数；日志文件 0600、目录 0700，单文件 1 MiB 并保留一份轮转文件。
- 覆盖 HTTP 200 解析失败、预检失败、`img serve` 请求/启动失败、取消、迁移和处理结果发布，便于定位以前没有日志的失败。

[完整使用指南](https://becomeopc.github.io/img/docs/0.4/)

### 下载与首次安装

- Apple silicon（M 系列）：下载 `macos_arm64.dmg`。
- Intel Mac：下载 `macos_x86_64.dmg`。
- 打开 DMG，将 Img.app 拖到 Applications；ZIP 也可解压后安装。
- **本版为 ad-hoc 签名的社区安装包，未经过 Apple 公证。** 如果首次打开被阻止，在「系统设置 → 隐私与安全性」找到 img，点击「仍要打开」。仅在确认下载来自本项目时继续；无需关闭系统保护。参见 [Apple 官方说明](https://support.apple.com/102445)。
- DMG 内附完整安装说明。最低 macOS 13。
- Windows x64：下载 `windows_x86_64.exe`，运行安装向导；ZIP 可便携使用。社区包未进行代码签名。
- Linux x64：下载 `linux_x86_64.deb`，使用 `sudo apt install ./img-desktop_*.deb`。支持 Ubuntu 24.04 / Debian 13 或更新版本，需要图形桌面、Vulkan 驱动和已解锁的 Secret Service。

### 首次使用与更新

设置默认存储源后，⌘⌥U 直接上传剪贴板，⌘⌥S 截图上传，成功后自动复制链接。

Windows / Linux 使用 Ctrl+Alt+U / Ctrl+Alt+S。Windows 支持区域截图和托盘；Linux Wayland 通过桌面门户处理截图与快捷键，取决于桌面环境的 GlobalShortcuts 支持，X11 保留原快捷键流程。Linux 托盘需要 StatusNotifier 支持；macOS 使用菜单栏入口。

「设置 → 关于与更新」可检查后续版本、下载并校验、退出并安装更新，保留原有配置和图库；也可手动替换。未公证的新版本可能需要再次允许打开。目录不可写时请使用 Finder 安装。

清理本机缓存、隐藏图库记录和删除远端文件分别操作。删除会确认具体存储源与对象，校验版本；清缓存保留图库、原文件与远端图片。

Windows 更新运行安装向导，Linux 更新请求系统权限后由包管理器安装；配置和图库保留。

每个 DMG / ZIP / EXE / DEB 均附 SHA-256 校验文件。CLI 使用「关于与更新 → 添加终端命令」即可启用。
