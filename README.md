# ReSession

<p align="center">
  <img src="resession.png" alt="ReSession" width="800" />
</p>

<p align="center">
  A lightweight, <strong>native</strong> local agent session manager — Claude Code, Codex and Antigravity in one place.<br/>
  <a href="README.zh-CN.md">中文文档</a> · <a href="docs/">Docs (中文)</a>
</p>

---

ReSession brings local Claude Code, Codex and Antigravity sessions into one browser and search view. Resuming runs the corresponding native CLI in a real terminal.

## Philosophy

1. **Native sessions only** — ReSession reads Claude's `~/.claude/projects/`, Codex's `~/.codex/sessions/` and Antigravity's `~/.gemini/antigravity/`, then resumes with the corresponding native CLI. No protocol proxying, no re-rendered TUI, no private session format.
2. **Thin shell** — proven wheels only: Tauri 2 (≈10 MB portable exe), xterm.js, portable-pty.
3. **Agent-agnostic core** — Claude, Codex and Antigravity each have a `SessionProvider` adapter for their own format and commands.

## Features

- **Find** — every session across every project; fuzzy title search + full-text search over conversation content (debounced, cache-backed, highlighted)
- **Replay** — read-only transcript rendering with markdown, code highlighting, collapsible tool calls and sidechain runs
- **Resume** — one click opens an embedded terminal running native `claude --resume`, `codex resume` or `agy --conversation`
- **Copy terminal text** — hold Option on macOS or Shift on Windows/Linux to select under mouse-reporting TUIs, then use the copy button or Cmd+C / Ctrl+Shift+C
- **Parallel** — PTYs live in the backend keyed by session; switch away and back without killing anything; busy/idle dots show what's working
- **Start** — choose Claude, Codex or Antigravity and start a session in any directory
- **Organize** — sessions grouped by project in a collapsible tree; archive noisy sessions to hide them, or trash finished Claude sessions (system trash, recoverable)
- **Filter by agent and scope** — multi-select toggle chips at the top of the list (show/hide Claude, Codex and Antigravity independently), plus project and time-range dropdowns that compose freely; provider badges on session rows, running chips and search hits
- **Rename** — non-destructive aliases stored in ReSession's own config; native `/rename` titles are recognized too
- **Portable** — single ~10 MB exe, statically linked CRT; only runtime dependencies are OS-shipped (WebView2, system UCRT)

## Status

Claude and Codex are both shipped and used daily on Windows and macOS; v0.10.0-beta.1 adds local Antigravity session discovery, replay, full-text search and `agy` CLI resume. v0.9.1 restored the UTF-8 locale fallback for new macOS terminal processes, fixing empty clipboard contents when ordinary dragging selects Chinese text in Claude's fullscreen mode. v0.9.0 added combined project/time filtering, per-provider accent colors and a new app icon, and moved agent-to-agent collaboration to the [tmux-agent](plugins/tmux-agent/) plugin. ReSession focuses on session search, replay and native resume. Deleting a Claude session moves its JSONL to the system trash; Codex and Antigravity native session files are not touched by ReSession's delete for now.

## Install

**Portable exe (recommended):** grab `resession.exe` from [Releases](../../releases), put it anywhere, double-click. Browsing and searching native sessions are read-only; explicitly deleting a Claude session moves its file to the system trash. ReSession's settings and logs live in `~/.resession/`.

**macOS app:** download the macOS arm64 `.app.zip` from [Releases](../../releases) and extract `ReSession.app`. The current CI bundle is not Developer ID signed and notarized; its bundle signature also fails validation. A quarantined download may therefore show **“ReSession.app is damaged and can’t be opened. You should move it to the Trash.”** This does not by itself prove that the ZIP download is corrupt, but the warning must not be ignored for an untrusted copy.

If you have verified that this exact app came from this project's release or CI artifact and accept the risk, the temporary workaround is to remove the quarantine attribute **only from that app** (replace the example path with its actual location):

```bash
xattr -dr com.apple.quarantine "/path/to/ReSession.app"
```

This does not repair the signature or notarize the app. Proper Developer ID signing and notarization are still required for normal macOS distribution; do not run the command on an app of uncertain origin or on the entire Downloads folder.

**Build from source:**

```bash
npm install
npm run tauri build -- --no-bundle   # → src-tauri/target/release/resession.exe
```

Prerequisites:

- **Node.js ≥ 20** and npm — frontend build and the Tauri CLI
- **Rust** via [rustup](https://rustup.rs) — `x86_64-pc-windows-msvc` toolchain on Windows, `aarch64-apple-darwin` on Apple silicon Macs
- **Windows**: Visual Studio 2022 Build Tools with the **C++ workload** (MSVC linker + Windows SDK); if linking can't find MSVC tools, run `vcvars64.bat` from `VC\Auxiliary\Build\` first
- **macOS**: Xcode Command Line Tools
- **Runtime (Windows)**: WebView2 Runtime (preinstalled on Windows 11)

Details and pitfall log in [docs/build.md](docs/build.md).

## Development

```bash
npm run tauri dev     # full dev mode (vite + hot reload)
npm run dev           # frontend only, in a browser, with mock data
cargo test            # Rust core and Tauri tests, including DTO contracts
```

[plugins/tmux-agent](plugins/tmux-agent/) is a companion Claude/Codex plugin that bridges local agent CLIs into tmux sessions (with its own test suite), independent of the desktop app.

⚠️ A **debug** build expects the vite dev server (`tauri dev`); double-clicking it shows `ERR_CONNECTION_REFUSED`. Standalone use = release build. More pitfalls in [docs/build.md](docs/build.md).

## Documentation

Documentation is currently written in Chinese:

| Doc | Content |
|---|---|
| [docs/design.md](docs/design.md) | Goals, non-goals, principles, UI layout |
| [docs/architecture.md](docs/architecture.md) | Modules, `SessionProvider` trait, data flow, platform matrix, ConPTY field notes |
| [docs/data-formats.md](docs/data-formats.md) | Observed Claude, Codex and Antigravity formats and the shared IR |
| [docs/build.md](docs/build.md) | Build modes, prerequisites, pitfall log, artifact checklist |
| [docs/roadmap.md](docs/roadmap.md) | Milestones and progress |

## License

[MIT](LICENSE)
