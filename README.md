<div align="center">
  <img src="docs/brand/crossagents-mark.svg" width="64" height="64" alt="CrossAgents" />
  <h1>CrossAgents</h1>
  <p>把多台电脑上的 AI 编程工具统一管起来，电脑、手机、网页随时远程指挥协作。</p>
  <p>
    <a href="README.en.md">English</a> ·
    <a href="https://github.com/wendadawen/CrossAgents/releases/latest">下载安装包</a> ·
    <a href="https://wendadawen.github.io/CrossAgents/">打开网页 / iOS 端</a>
  </p>
</div>

## 核心特性

- **多机统一调度**：以 1 台主机为中心，纳管你的 Mac、Windows 和 Linux，本地与远程机器上的 AI 工具和代码仓库一处管理。
- **主流编程 CLI 一站式接入**：支持 Claude Code、Codex、Cursor CLI、Antigravity、Qoder、CodeBuddy 等，支持多账号隔离、中转 / API 账号、独立代理与额度查看。
- **单人对话 & 多 Agent 团队协作**：既可直接单聊，也可由强模型拆解计划、并行派发实现、校验后由你确认合并。
- **五端一致 + 免公网 IP 直连**：macOS、Windows、Android、iOS、浏览器共用一套界面，配对码或扫码即刻加密直连。

## 下载与入口

安装包统一发布在 [GitHub Releases](https://github.com/wendadawen/CrossAgents/releases/latest)（`.sig`、`.app.tar.gz`、`latest.json` 仅供自动更新，无需手动下载）：

| 平台 | 获取方式 |
|---|---|
| **macOS** (Apple Silicon) | `CrossAgents-Tauri-<版本>-arm64.dmg` |
| **Windows** (x64) | `CrossAgents-Tauri-<版本>-x64-setup.exe` |
| **Linux** (x64 / arm64) | `CrossAgents-Headless-<版本>-linux-{x64,arm64}.tar.gz` |
| **Android** | `CrossAgents-Android-<版本>-arm64.apk` |
| **iOS / 浏览器** | 打开 [wendadawen.github.io/CrossAgents](https://wendadawen.github.io/CrossAgents/)（Safari 可「添加到主屏幕」） |

## 三步上手

1. **开启中心主机**
   - 桌面端：**设置 → 连接 → 共享本机 → 开启 → 生成配对码**。
   - Linux 无头版：`crossagents hub start && crossagents link on && crossagents link invite`
2. **接入其他电脑**（可选）
   - 桌面端：**设置 → 连接 → 连接主机**，粘贴配对码即可。
   - Linux：`crossagents node join "ca1-你的配对码"`（重启后 `crossagents node up`）。
3. **手机 / 浏览器控制**
   - 打开 Android 客户端或网页端，扫码或粘贴配对码即可使用。需要远程开终端或管理设备时，在中心端 **设置 → 设备** 调为「管理」权限。

## 本地开发

需要 Rust（[`rust-toolchain.toml`](rust-toolchain.toml)）与 Node.js 24：

```sh
cargo check --workspace --tests --locked
node scripts/arch-guard.mjs --require-cargo
cd apps/gui && npm ci && npm run preview:mock
```

## 文档

- [架构设计](docs/ARCHITECTURE.md) · [开发指南](docs/DEVELOPMENT.md) · [CLI 驱动](docs/CLI-DRIVERS.md) · [安全模型](docs/SECURITY-MODEL.md) · [更新日志](CHANGELOG.md)

## 开源许可

基于 [Apache License 2.0](LICENSE) 开源，版权声明见 [NOTICE](NOTICE)（上游原始版权：`Copyright 2026 L1nkkkk`）。
