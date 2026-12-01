<div align="center">
  <img src="docs/brand/crossagents-mark.svg" width="72" height="72" alt="CrossAgents" />
  <h1>CrossAgents</h1>
  <p><strong>把多台电脑上的 AI 编程工具统一管起来，电脑、手机、网页随时远程指挥协作</strong></p>
  <p>
    <a href="README.en.md">English</a> ·
    <a href="https://github.com/wendadawen/CrossAgents/releases/latest">下载安装包</a> ·
    <a href="https://wendadawen.github.io/CrossAgents/">打开网页 / iOS 端</a>
  </p>
</div>

---

## 能做什么

- **多台机器统一调度**：以 1 台主机为中心，纳管你的 Mac、Windows 和 Linux，本地或远程机器上的 AI 工具和代码仓库都能在同一个界面里直接操作。
- **主流 AI 工具一站式接入**：支持 Claude Code、Codex、Gemini CLI、Cursor CLI、Antigravity、Qoder、CodeBuddy、With 等多种工具，支持额度查看。Claude、Codex、Qoder 的账号直接在 CrossAgents 里登录，可多账号切换，也可以加中转 / API 账号；Antigravity、Cursor、CodeBuddy 只使用本机登录。
- **多 Agent 分工协作**：可以单独对话，也可以派发协同任务——强模型拆解与代码评审，其他模型并行实现，通过检查后再由你确认合并。
- **五端界面与功能一致**：macOS、Windows、Android、iOS、浏览器共用同一套界面，对话、协同工作、文件浏览、Git 差异和额度统计全部可用。
- **开箱直连**：不需要公网 IP，也不需要额外安装组网软件，用配对码或扫码即可跨网络连回自己的设备。

## 下载与入口

安装包统一发布在 [GitHub Releases](https://github.com/wendadawen/CrossAgents/releases/latest)：

| 平台 | 获取方式 | 说明 |
|---|---|---|
| **macOS** (Apple Silicon) | `CrossAgents-Tauri-<版本>-arm64.dmg` | 完整桌面版，可直接当中心或连远程主机 |
| **Windows** (x64) | `CrossAgents-Tauri-<版本>-x64-setup.exe` | 完整桌面版，可直接当中心或连远程主机 |
| **Linux** (x64 / arm64) | `CrossAgents-Headless-<版本>-linux-x64.tar.gz` / `linux-arm64.tar.gz` | 命令行版，适合 24 小时服务器或无界面主机 |
| **Android** | `CrossAgents-Android-<版本>-arm64.apk` | 手机客户端，支持扫码一键配对 |
| **iOS / 任意浏览器** | 打开 [wendadawen.github.io/CrossAgents](https://wendadawen.github.io/CrossAgents/) | iPhone 用 Safari「添加到主屏幕」即可像 App 一样使用 |

> 提示：Release 列表中的 `.sig`、`.app.tar.gz` 和 `latest.json` 用于软件内自动更新，手动安装时无需下载。

## 三步上手

### 1. 选一台机器作为中心主机

- **Mac / Windows**：打开软件进入 **设置 → 连接 → 共享本机**，点击 **开启**，再点 **生成配对码**（页面会同时给出配对码和二维码）。
- **Linux 服务器 / VPS**：解压后在终端运行三条命令：
  ```sh
  crossagents hub start        # 后台启动中心服务
  crossagents link on          # 开启远程连接入口（重启自动保持）
  crossagents link invite      # 生成一次性配对码
  ```

### 2. 把其它电脑接入中心

- **Mac / Windows 桌面端**：打开 **设置 → 连接 → 连接主机**，粘贴配对码并点连接即可；默认会自动开启「把这台电脑作为执行节点」，把这台电脑上的 AI 工具一并共享给中心。
- **Linux 机器**：运行下方命令一键加入（`--name` 和 `--cwd` 可省略）：
  ```sh
  crossagents node join "ca1-你的配对码" --name my-linux --cwd ~/projects
  ```
  以后机器重启重新上线，运行 `crossagents node up` 即可；查看状态运行 `crossagents node status`。

### 3. 手机与浏览器随时控制

- **Android**：安装 `.apk` 后直接点 **扫码配对**（扫中心页面上的二维码）或粘贴配对码。
- **iPhone / 电脑浏览器**：打开 [wendadawen.github.io/CrossAgents](https://wendadawen.github.io/CrossAgents/)，扫码或粘贴配对码即刻进入完整工作台。

## 小贴士与权限

- **设备权限**：通过配对码新接入的设备默认为读写权限，可正常对话和派发任务；若需远程开终端、修改 Agent 权限或管理其他设备，请在中心电脑的 **设置 → 设备** 中把该设备调整为「管理」。

## 架构概览

CrossAgents 采用「中心 Hub + 执行 Node + 多端统一客户端」的分层架构：

- **中心 Hub（`crossagents-hub`）**：持有全局状态与 SQLite 存储（`crossagents-store-sqlite`），对外提供本地 HTTP/SSE API（`crossagents-api-types` 并通过 `ts-rs` 导出 `bindings/`），并负责内置终端、Git 差异与工作区管理。
- **执行节点与驱动（`crossagents-node` / `crossagents-drivers` / `crossagents-plugins`）**：在中心本机或远程 Linux/macOS/Windows 机器上以统一协议运行各类 AI CLI（`claude_native`、`codex_native`、`cursor_native`、`antigravity_native`、`codebuddy_native`、`qoder_native` 与通用 `acp`），完成账号隔离、代理与额度探测。
- **多 Agent 编排（`crossagents-orchestrator`）**：调度多 Agent 协作任务、隔离工作区、自动化校验与合入流程。
- **端到端加密直连（`crossagents-link` / `crossagents-link-wasm`）**：基于 `iroh` QUIC 打洞与中继，让桌面端（`apps/gui/src-tauri`）、Android 端（`apps/android`）及浏览器 / iOS PWA（`apps/gui`）安全连回中心 Hub。

## 从源码构建与开发

环境要求：[`rust-toolchain.toml`](rust-toolchain.toml) 指定的 Rust 工具链（`1.99`）与 **Node.js 24**。

```sh
# 1. 检查全工作区 Rust 编译（含测试目标）
cargo check --workspace --tests --locked

# 2. 构建命令行版 Hub/Node 与 Link 二进制
cargo build --release --locked -p crossagents-cli -p crossagents-link

# 3. 安装并启动前端界面（Mock 数据预览，无需启动本地 Hub）
cd apps/gui
npm ci
npm run preview:mock

# 4. 前端类型检查、单测与 UI 指标检查
npm run typecheck
npm test

# 5. 修改 crates/api-types 后同步重新生成 bindings/
cargo test -p crossagents-api-types --lib --locked
```

更多本地开发、macOS 测试注意事项与多端打包方式请参考 [开发指南](docs/DEVELOPMENT.md)。

## 文档

- [架构设计（Architecture）](docs/ARCHITECTURE.md)
- [开发与构建指南（Development）](docs/DEVELOPMENT.md)
- [CLI 驱动与账号隔离（CLI Drivers）](docs/CLI-DRIVERS.md)
- [安全模型与权限边界（Security Model）](docs/SECURITY-MODEL.md)
- [更新日志（Changelog）](CHANGELOG.md)

## 参与贡献与安全

- 欢迎阅读 [贡献指南（CONTRIBUTING.md）](CONTRIBUTING.md) 与 [行为准则（CODE_OF_CONDUCT.md）](CODE_OF_CONDUCT.md) 后提交 Issue 或 Pull Request。
- 如发现安全漏洞，**请勿**在公开 Issue 中披露，请按照 [安全策略（SECURITY.md）](SECURITY.md) 通过 GitHub Security Advisories 私密报告。

## 开源许可与致谢

- 本项目基于 [Apache License 2.0](LICENSE) 开源，完整版权声明见 [NOTICE](NOTICE)。
- 上游原始版权归属：`Copyright 2026 L1nkkkk`（Apache-2.0）。
