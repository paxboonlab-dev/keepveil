# Keepveil

[English](README.md) | 简体中文

**Local-First 的 KDBX 4 密码管理器与 AI Agent 凭证中心（Credential Hub）—— 密码不经过第三方服务器，API Key 永不进入大模型上下文。**

[下载最新版本](https://github.com/paxboonlab-dev/keepveil/releases) · [App Store (iOS & iPadOS)](https://apps.apple.com/app/id6850547500) · [AI Agent 凭证安全设计](docs/AGENT_SECRETS.md) · [系统架构](docs/ARCHITECTURE.md) · [安全说明](SECURITY.md)

> **状态说明：** 个人开源项目，尚未经过独立安全审计。使用风险自负，请定期备份你的 `.kdbx` 密码库文件。如发现安全漏洞请私下报告，详见 [SECURITY.md](SECURITY.md)。

| 浅色模式 | 深色模式 |
|---|---|
| ![](docs/screenshots/main-light.jpg) | ![](docs/screenshots/main-dark.jpg) |

---

## 为什么做 Keepveil？

1. **别再把 `.env` 明文 API Key 交给 AI Agent 了**：即便是 `op run` 或传统环境变量注入，真实密钥依然存在于子进程环境变量中——AI 执行一次 `printenv`、`curl -v`，或网页/Issue 里的 Prompt Injection 都能直接把密钥套走。Keepveil 只给 Agent **可随时吊销的幽灵占位符（`kvp_...`）**，真实密钥在本地盲代理出口处经过 `allowedHosts`、`allowedMethods` 和桌面端交互式审批后才动态注入。
2. **个人密码不该被云厂商和订阅制锁死**：底层采用标准 **KDBX 4** 格式（`Argon2id + AES-256`），与 KeePassXC / Strongbox / KeePassium / KeePassDX 完全互通；同步直接走你自己的 iCloud Drive、Dropbox、OneDrive 或坚果云 WebDAV，零自建服务器。

---

## AI Agent 凭证中心（盲代理 + MCP + 桌面审批）

```text
+----------------------------------+    kvp_... / MCP     +------------------------------------------+
| AI Agent / 生成的脚本             | -------------------> | Keepveil 桌面端（已解锁的 KDBX 4 密码库）   |
| (Claude Code, Cursor, Codex,     |                      |                                          |
|  Windsurf, Antigravity, CLI...)  | <------------------- |  租约调度 (Lease Broker) + 域名/方法策略  |
+----------------------------------+  [REDACTED] 脱敏后响应 + 写操作桌面弹窗审批（Interactive Modal）    |
                                                          +------------------------------------------+
                                                                               |
                                                                 出口注入真实 API Key
                                                                               v
                                                          +------------------------------------------+
                                                          | 上游目标 API（如 api.github.com）          |
                                                          +------------------------------------------+
```

- **密钥全程不进 LLM 上下文**：Agent 只能看到元数据（`slug`、`baseUrl` 与非敏感字段）及有时效的幽灵 Token（`kvp_...`）。桌面端一旦锁库，所有活跃租约立刻失效。
- **双模式本地盲代理**：
  - **隐身反向代理**（`http://127.0.0.1:17443/p/<slug>`）：无需安装 CA 证书；自动剥离 `Via`、`X-Forwarded-For`、`Forwarded` 等代理特征头；禁用自动重定向，防止 `301`/`302` 把注入的密钥泄露给第三方域名。
  - **选择性 HTTPS `CONNECT` 正向代理**（`keepveil-cli run --proxy -- ...`）：通过本地 ECDSA P-256 CA 仅拦截白名单域名，让 `gh`、`curl` 或写死 Base URL 的官方 SDK 无需改代码即可接入盲代理，其余流量完全直连不受影响。
- **细粒度护栏与人工审批**：
  - 支持按凭证配置 `allowedHosts`、`allowedMethods` 与 `writePolicy`（`allow` / `ask` / `deny`），高危写操作直接在桌面端弹窗确认。
  - 支持 `bearer`、`header`、`query`、`basic`、`token_exchange`（内存换取缓存）与 `phantom` 多种鉴权模式。
  - 自动拦截跨 `slug` 偷渡（如把 GitHub 的 `kvp_...` 发给其他上游），返回 `403 Forbidden` 并写入审计日志。
- **响应体与 SSE 流式滑动窗口脱敏**：即便上游接口在报错或响应流中回显了密钥（原文、URL 编码或 Base64 形式），代理也会在返回给 Agent 前统一替换为 `[REDACTED]`。
- **内置 MCP Server 与一键客户端配置**：`keepveil-cli mcp` 提供 `keepveil_list_secrets`、`keepveil_request_credential`、`keepveil_http_request` 工具；在桌面端 **设置 → AI Agents** 中可一键为 **Claude Code、Claude Desktop、Cursor、Windsurf、Codex、Antigravity** 写入 MCP 配置并安装 Skill。

> 登录密码、银行卡、安全笔记、身份信息等非 API 条目默认完全对 AI 不可见；只有显式开启 `agentExposed = true` 的 API 凭证才会被发现或租借。完整威胁模型见 [docs/AGENT_SECRETS.md](docs/AGENT_SECRETS.md)。

---

## Local-First 全平台密码管理器（标准 KDBX 4）

- **标准 KDBX 4 文件**：`Argon2id + AES-256` 加密，兼容 KeePassXC / Strongbox / KeePassium / KeePassDX，随时可迁走、零厂商锁定。
- **无服务器多端同步**：直接放在 iCloud Drive / Dropbox / OneDrive 目录，或连接坚果云等 WebDAV 服务，多端冲突按条目级时间戳自动合并。
- **一套 Rust 核心驱动全平台原生客户端**：
  - **桌面端**：Tauri 2 + React，支持 macOS / Windows / Linux。
  - **浏览器插件**：支持 Chrome / Edge / Brave / Firefox，通过 Native Messaging 与桌面端通信，密钥不离开桌面进程；支持 TOTP 与 Passkey。
  - **Android**：Kotlin + Jetpack Compose（`vault-ffi` Rust 核心），支持系统级自动填充、生物识别解锁、文件选择器与 WebDAV 同步，适配平板/折叠屏双栏（`700 dp+`）。
  - **iOS**：SwiftUI（`vault-ffi` Rust 核心），支持 iPhone / iPad、Safari 与应用内密码自动填充、面容/触控 ID 解锁、iCloud 云盘（通过「文件」App）与 WebDAV 同步。
- **一键从 Bitwarden 迁移**：支持导入 Bitwarden `.json`、`.csv` 及带密码保护的 `.json` 导出文件，完整保留 TOTP。

---

## 竞品对比

| 能力维度 | Keepveil | 1Password | Bitwarden | KeePassXC |
|---|---|---|---|---|
| **存储格式与锁定风险** | 标准 **KDBX 4**（开放格式） | 专有云格式 | 专有库 / JSON | 标准 **KDBX 4**（开放格式） |
| **同步方式** | 无服务器（iCloud / 坚果云 WebDAV / 网盘） | 仅官方付费云 | 官方云 / 自建后端 | 手动 / 网盘文件 |
| **AI Agent 盲代理**（密钥不进环境/上下文） | **支持**（`kvp_...` + 代理 + 响应脱敏） | 部分（`op run` 仍会进子进程环境变量） | 不支持（运行时注入真密钥） | 不支持 |
| **内置 MCP + 桌面端写操作审批** | **支持**（`keepveil-cli mcp` + 弹窗确认） | MCP / Touch ID | MCP / Secrets Manager | 不支持 |
| **桌面 + 扩展 + 原生 iOS & Android** | **支持**（统一 Rust Core） | 支持 | 支持 | 仅桌面端（移动端靠第三方） |
| **开源协议** | **GPL-3.0**（免费开源） | 闭源收费 | AGPL / GPL + 付费版 | GPL-3.0 |

---

## 快速上手

### 1. 安装 Keepveil

- **macOS（Apple Silicon 与 Intel，已签名并公证）、Windows (x64) 与 Linux (x64)：** 前往 [GitHub Releases](https://github.com/paxboonlab-dev/keepveil/releases) 下载预编译安装包。
- **iOS（iPhone 与 iPad）：** 已上架 [Apple App Store](https://apps.apple.com/app/id6850547500)（海外区，源码保持 GPL-3.0 开源，可自行编译）。
- **浏览器插件：** 已上架 [Firefox Add-ons](https://addons.mozilla.org/en-US/firefox/addon/keepveil/)（Chrome Web Store 与 Edge Add-ons 审核中，也可按下方步骤从源码加载）。
- **Android：** 即将上架 Google Play，也可按下方步骤从源码构建。

首次启动选择密码库位置（本地目录、自动探测到的 iCloud Drive / Dropbox / OneDrive 目录，或坚果云 WebDAV）并设置主密码；可在 **设置 → 导入** 中直接导入 Bitwarden 导出文件。

### 2. 接入 AI Agent（1 分钟）

1. 打开 Keepveil 桌面端 **设置 → AI Agents**，勾选你正在使用的客户端（**Claude Code / Claude Desktop / Cursor / Windsurf / Codex / Antigravity**）并点击 **应用**，即可自动注册 MCP Server 并安装对应 Skill。
2. 也可以在脚本或终端工作流里直接使用 `keepveil-cli`：

```bash
# 列出已对 AI 开放的 API 凭证（仅元数据，绝不输出真实密钥）
keepveil-cli secret list --json

# 使用幽灵 Token (kvp_...) 与隐身反向代理运行脚本
keepveil-cli run --use github -- python3 check_github.py

# 对写死域名的 CLI/SDK 启用选择性 HTTPS 正向代理
keepveil-cli run --use github --proxy -- gh pr list

# 生成零明文的 .env 文件（仅包含幽灵占位符与本地代理地址）
keepveil-cli env-file --use github --out .env
```

还可以在项目根目录放置 `.keepveil.toml` 清单文件：

```toml
use = ["github", "steam"]

[env]
GH_TOKEN = "keepveil://github/secret"
GH_BASE = "keepveil://github:proxy"
```

之后直接执行 `keepveil-cli run -- python3 script.py` 即可。

### 3. 连接浏览器插件

1. 在桌面端 **设置 → 浏览器集成** 中勾选浏览器并点击 **应用**（写入 Native Messaging 清单）。
2. 在浏览器加载扩展目录（Chrome / Edge / Brave 使用 `apps/extension/dist/chrome`，Firefox 使用 `apps/extension/dist/firefox/manifest.json`）。
3. 点击插件图标 → **"连接 Keepveil"**，并在桌面端确认配对。

---

## 仓库目录结构

| 路径 | 内容 |
|---|---|
| `crates/vault-core` | 核心库：KDBX 4 读写、数据模型、API 凭证、Bitwarden 导入、TOTP、URL 匹配、冲突合并、WebDAV |
| `crates/vault-agent` | AI Agent 租约调度、幽灵 Token 替换、隐身反向代理 & 选择性 HTTPS 正向代理、本地 ECDSA P-256 CA、流式脱敏、审计日志 |
| `crates/vault-cli` | 命令行工具与 stdio MCP Server（`secret`、`run`、`env-file`、`lease`、`http`、`mcp` 及常规库管理命令） |
| `crates/vault-ipc` | 桌面端、Native Host 与 Agent CLI 共用的 Socket/命名管道协议与帧格式 |
| `crates/native-host` | 浏览器 Native Messaging 宿主进程（纯转发代理） |
| `crates/vault-ffi` | 给移动端用的 `vault-core` UniFFI 绑定 |
| `apps/desktop` | Tauri 2 桌面端（`src/` React 前端，`src-tauri/` Rust 后端） |
| `apps/extension` | 浏览器插件（Chrome / Edge / Brave / Firefox） |
| `apps/android` | Android 应用（Kotlin、Jetpack Compose、自动填充服务） |
| `apps/ios` | iOS 应用（Swift、SwiftUI、密码自动填充扩展） |
| `docs/ARCHITECTURE.md` | 系统架构与接口契约 |
| `docs/AGENT_SECRETS.md` | AI Agent 凭证中心威胁模型、协议与路线图 |

---

## 从源码构建与开发

<details>
<summary><strong>桌面端（macOS / Windows / Linux）</strong></summary>

```bash
cd apps/desktop && pnpm install && pnpm tauri:dev
```

打包可安装应用：`pnpm tauri:build`（产物在 `target/release/bundle/`；Windows 下生成 `.msi` 和 NSIS `-setup.exe`）。发布产物会自动剥离构建路径与构建者用户名。

在 Apple Silicon 上交叉编译 Intel Mac 安装包：

```bash
rustup target add x86_64-apple-darwin
pnpm tauri:build -- --target x86_64-apple-darwin   # 产物在 target/x86_64-apple-darwin/release/bundle/
```

Windows 构建需要 Rust（MSVC 工具链）以及安装了"使用 C++ 的桌面开发"工作负载的 Visual Studio / Build Tools；Windows 11 已自带 WebView2 运行时。

</details>

<details>
<summary><strong>浏览器插件</strong></summary>

```bash
cd apps/extension && pnpm install && pnpm build   # 产物在 dist/chrome 与 dist/firefox
```

</details>

<details>
<summary><strong>Android（Kotlin + Jetpack Compose + Rust Core）</strong></summary>

```bash
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
node scripts/build-android-core.mjs        # Rust 核心 -> app/src/main/jniLibs + Kotlin 绑定
cd apps/android && ./gradlew assembleDebug # 产物在 app/build/outputs/apk/debug/app-debug.apk
```

需要 Android SDK（`compileSdk 37`）、NDK（`ANDROID_HOME` 或 `ANDROID_NDK_HOME`）以及 JDK 17+。首次启动可通过系统文件选择器选取 `.kdbx`（Google Drive、坚果云、OneDrive 或任意文档提供方，修改会合并回同一文件），或填写 WebDAV 服务器（如坚果云和应用密码）。加密密码库会缓存在本地支持离线解锁，修改在后台同步。在 **设置 → 密码和账号 → 自动填充服务** 中开启自动填充。网页域名仅信任已知浏览器上报，其他应用按包名匹配（`androidapp://<包名>`）。平板、折叠屏与分屏（`700 dp+`）下支持左列表右详情并排显示。

</details>

<details>
<summary><strong>iOS（SwiftUI + 自动填充扩展 + Rust Core）</strong></summary>

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
brew install xcodegen                      # 可选：从 project.yml 重新生成 apps/ios/Keepveil.xcodeproj
node scripts/build-ios-core.mjs            # Rust 核心 -> apps/ios/Frameworks/VaultFFI.xcframework + Swift 绑定
open apps/ios/Keepveil.xcodeproj           # 然后在 iPhone 或 iPad 上运行 Keepveil scheme
```

需要 Xcode 16 及以上（iOS 17+）。请在 **Signing & Capabilities** 中为 `Keepveil` 和 `KeepveilAutoFill` 两个 target 配置开发团队（App Group `group.com.paxboon.keepveil` 与自动填充能力依赖开发团队配置）。首次启动可通过「文件」App 选取 iCloud 云盘同步的 `.kdbx` 或配置 WebDAV，然后在 **设置 → 通用 → 自动填充与密码** 中启用 Keepveil，即可在 Safari 与各应用中使用面容/触控 ID 自动填充。iPad 上列表与条目支持并排显示。

</details>

<details>
<summary><strong>CLI 常用命令与测试数据脱敏</strong></summary>

```bash
cargo run -p vault-cli -- import-bitwarden ~/Keepveil.kdbx ~/Downloads/bitwarden_export.json
cargo run -p vault-cli -- ls ~/Keepveil.kdbx
cargo run -p vault-cli -- totp ~/Keepveil.kdbx GitHub
```

主密码可通过 `--password`、环境变量 `KEEPVEIL_PASSWORD` 或交互式输入提供。

将真实 Bitwarden 导出文件脱敏为测试数据（仅用 Python 标准库、不联网）：

```bash
python3 -I scripts/sanitize-bitwarden.py <导出文件所在目录> <输出目录>
```

</details>

<details>
<summary><strong>测试与 CI</strong></summary>

```bash
# 核心库、Agent 盲代理与 CLI
cargo test -p vault-core
cargo test -p vault-agent
cargo run -p vault-cli -- --help

# 桌面后端端到端测试（Tauri mock runtime，不开窗口）
cargo test -p keepveil

# 桌面端与浏览器插件
cd apps/desktop && pnpm install && pnpm tauri dev
cd apps/extension && pnpm install && pnpm build
```

CI 会在每次 push 和 PR 时在 macOS / Windows / Linux 上运行测试；推送 `v0.1.5` 这样的 tag 会构建 Windows (x64) 和 Linux (x64) 桌面端安装包并附到 GitHub Release 草稿中，浏览器插件压缩包可通过 `workflow_dispatch` 手动构建。

</details>

---

## 安全

请不要在公开 issue 中披露安全漏洞。私下报告方式及安全设计概览请参见 [SECURITY.md](SECURITY.md)。

## 许可证

[GNU General Public License v3.0（GPL-3.0-only）](LICENSE)。

Keepveil 的名称、应用图标及品牌视觉素材不包含在 GPLv3 授权范围内，保留所有权利；衍生版本需使用不同的名称与图标。官方应用商店分发版本（如 Apple App Store）由版权所有者以独立商业条款发布。
