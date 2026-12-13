# ReSession

<p align="center">
  <img src="resession.png" alt="ReSession" width="800" />
</p>

<p align="center">
  轻量的<strong>原生</strong>本地 Agent 会话管理器——Claude Code、Codex 与 Antigravity，一个入口。<br/>
  <a href="README.md">English</a> · <a href="docs/">文档</a>
</p>

---

ReSession 统一浏览、搜索和回放本地 Claude Code、Codex 与 Antigravity 会话；恢复时启动对应的原生 CLI，不代理 Agent 协议。

## 核心原则

1. **原生会话唯一事实源**——读取 Claude 的 `~/.claude/projects/`、Codex 的 `~/.codex/sessions/` 与 Antigravity 的 `~/.gemini/antigravity/`；恢复时在真终端运行对应 CLI。不代理协议、不重渲染 TUI、不建私有会话格式
2. **薄壳**——全用现成轮子：Tauri 2（≈10MB 绿色单文件）、xterm.js、portable-pty
3. **Agent 无关核心**——Claude、Codex、Antigravity 的格式和命令各自收口在 `SessionProvider` 适配器里

## 功能

- **找会话**——跨全部项目浏览；标题模糊搜索 + 会话正文全文搜索（防抖、缓存加速、命中高亮）
- **看回放**——只读转录渲染：markdown、代码高亮、工具调用/子 agent 段落折叠
- **恢复**——一键在内嵌真终端运行 `claude --resume`、`codex resume` 或 `agy --conversation`，全彩 TUI 原样运行
- **复制终端内容**——TUI 接管鼠标时，macOS 按住 Option、Windows/Linux 按住 Shift 拖选，再用复制按钮或 Cmd+C / Ctrl+Shift+C 复制
- **并行**——PTY 常驻后端（以会话 id 为键），切走切回不丢；忙/闲圆点实时显示哪个在干活
- **开新的**——选择 Claude、Codex 或 Antigravity，在任意目录启动全新会话（已知项目 / 文件夹选择器 / 手动路径）
- **整理**——会话按项目分组收进可折叠的项目树；吵闹的会话可归档隐藏，完成的 Claude 会话可删除（移入系统废纸篓，可恢复）
- **按 Agent 和范围筛选**——列表顶部的多选芯片独立显隐 Claude / Codex / Antigravity，另配项目与时间下拉自由叠加；会话行、运行中条和搜索结果都带 Provider 徽标
- **改名**——非破坏性别名存在 ReSession 自己的配置里；原生 `/rename` 标题也能识别
- **绿色单文件**——约 10MB exe，CRT 静态链接；运行期只依赖系统自带组件（WebView2、系统 UCRT）

## 当前状态

Claude 与 Codex 均已发布并在 Windows/macOS 日常使用；v0.10.0-beta.1 新增本地 Antigravity 会话发现、转录回放、全文搜索与 `agy` CLI 恢复支持。v0.9.1 为 macOS 新建的终端进程补回默认 UTF-8，修复 Claude 全屏模式普通拖选中文后剪贴板为空的问题。v0.9.0 新增项目/时间组合筛选、Provider 代表色与新图标，跨 Agent 协作改由 [tmux-agent](plugins/tmux-agent/) 插件承担。ReSession 专注会话搜索、回放与原生恢复。删除 Claude 会话会将其 JSONL 移入系统废纸篓；Codex 与 Antigravity 的原生会话文件暂时不受 ReSession 删除操作影响。

## 安装

**绿色 exe（推荐）**：从 [Releases](../../releases) 下载 `resession.exe`，放哪都行，双击即用。浏览与搜索只读原生会话；显式删除 Claude 会话时会移入系统废纸篓。ReSession 自有设置和日志存于 `~/.resession/`。

**macOS App**：从 [Releases](../../releases) 下载 macOS arm64 的 `.app.zip`，解压得到 `ReSession.app`。当前 CI 产物尚未完成 Developer ID 签名与公证，App 包的签名校验也未通过。带有下载隔离标记时，macOS 可能提示 **“ReSession.app 已损坏，无法打开。你应该将它移到废纸篓。”** 这不一定是 ZIP 下载损坏，但来源不明的副本不能忽略此警告。

仅在确认**这一份 App**来自本项目的 Release 或 CI 产物、并接受风险后，才可临时移除它的隔离标记（将示例路径换成实际位置）：

```bash
xattr -dr com.apple.quarantine "/path/to/ReSession.app"
```

此操作不会修复签名，也不等于完成公证。面向普通用户正式分发仍需 Developer ID 签名和 Apple 公证；不要对来源不明的 App 或整个下载目录执行此命令。

**源码构建**：

```bash
npm install
npm run tauri build -- --no-bundle   # → src-tauri/target/release/resession.exe
```

前置依赖：

- **Node.js ≥ 20** 与 npm——前端构建和 Tauri CLI
- **Rust**（经 [rustup](https://rustup.rs) 安装）——Windows 用 `x86_64-pc-windows-msvc` 工具链，Apple silicon Mac 用 `aarch64-apple-darwin`
- **Windows**：VS 2022 Build Tools 的 **C++ 工作负载**（提供 MSVC 链接器与 Windows SDK）；链接阶段若找不到 MSVC 工具，先执行 `VC\Auxiliary\Build\vcvars64.bat`
- **macOS**：Xcode Command Line Tools
- **运行期（Windows）**：WebView2 Runtime（Win11 自带）

细节与踩坑实录见 [docs/build.md](docs/build.md)。

## 开发

```bash
npm run tauri dev     # 完整开发模式（vite + 热重载）
npm run dev           # 纯前端浏览器模式（mock 数据）
cargo test            # Rust 核心与 Tauri 测试（含 DTO 契约）
```

[plugins/tmux-agent](plugins/tmux-agent/) 是配套的 Claude/Codex 插件：把本地 Agent CLI 桥接进 tmux 会话（自带测试套件），独立于桌面应用。

⚠️ **debug 版 exe 不能直接双击**：debug 构建加载 `devUrl`（localhost:5173），必须先有 vite 开发服务器（即用 `tauri dev`），否则窗口报 `ERR_CONNECTION_REFUSED`。单独运行请用 release 版。更多坑见 [docs/build.md](docs/build.md)。

## 文档

| 文档 | 内容 |
|---|---|
| [docs/design.md](docs/design.md) | 目标、非目标、设计原则、UI 布局 |
| [docs/architecture.md](docs/architecture.md) | 模块划分、`SessionProvider` 接口、数据流、平台矩阵、ConPTY 实战笔记 |
| [docs/data-formats.md](docs/data-formats.md) | Claude/Codex/Antigravity 实测格式与 IR 定义 |
| [docs/build.md](docs/build.md) | 构建模式、环境前置、踩坑实录、产物检查清单 |
| [docs/roadmap.md](docs/roadmap.md) | 里程碑与进度 |

## License

[MIT](LICENSE)
