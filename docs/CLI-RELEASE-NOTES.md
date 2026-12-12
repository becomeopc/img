## img CLI 0.4.1

上传诊断补丁；保留 0.4 的图床管理、图片处理、图库、同步和文章维护能力。

- 每次上传尝试写入应用数据目录下的 `logs/upload.log`，包含开始、重试、成功、失败、复用与预检阶段。
- 记录时间、存储服务、目标主机、HTTP 状态或等价错误码、错误摘要、文件大小和类型；不记录图片内容、文件名、凭据、请求正文或 URL 路径与查询参数。
- 日志单文件上限 1 MiB，保留一份轮转文件；日志目录 0700、文件 0600，并支持多进程并发写入。
- 桌面版「设置 → 诊断与恢复 → 导出诊断包」可导出近期日志、应用版本、系统信息和脱敏配置摘要。
- `migrate`、处理结果发布、`img serve` 请求/启动错误和 HTTP 200 解析失败也会进入同一诊断链路。

提供 macOS ARM64 / x86_64、Linux ARM64 / x86_64、Windows x86_64 安装产物。桌面安装包已内置 CLI，无需重复安装。

[安装与更新](https://becomeopc.github.io/img/install/#cli) · [0.4 使用指南](https://becomeopc.github.io/img/docs/0.4/) · [English guide](https://becomeopc.github.io/img/en/docs/0.4/)

### English

img CLI 0.4.1 is an upload-diagnostics patch. Every CLI, desktop and `img serve` upload attempt now writes a structured entry to `logs/upload.log` with time, provider, target host, HTTP status or equivalent error code, error summary, file size and type. Start, retry, success, failure, reuse and local preparation stages are covered. Logs never contain image or file contents, file names, credentials, tokens, request bodies, URL paths or query parameters, and rotate at 1 MiB with one archive.

The desktop app can export recent logs, app version, system information and a redacted settings summary through Settings → Diagnostics & recovery. Migration, processing publish, editor server errors, startup failures and HTTP 200 response-parse failures are included in the same diagnostic path. All 0.4 commands remain compatible.
