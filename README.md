<p align="center">
  <img src="frontend/src-tauri/icons/icon.png" alt="Grafyn" width="128" height="128">
</p>

<h1 align="center">Grafyn</h1>

<p align="center">
  Canvas-first thinking, durable Markdown memory, note curation, and twin-ready export.
  <br>
  <strong>Windows</strong> &middot; <strong>macOS</strong> &middot; <strong>Linux</strong>
</p>

<p align="center">
  <a href="https://github.com/WKJBryan/Grafyn/releases/latest"><img src="https://img.shields.io/github/v/release/WKJBryan/Grafyn?style=flat-square&color=blue" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-green?style=flat-square" alt="License: AGPL-3.0"></a>
  <a href="https://github.com/WKJBryan/Grafyn/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/WKJBryan/Grafyn/test.yml?branch=main&style=flat-square&label=tests" alt="Tests"></a>
  <a href="https://github.com/WKJBryan/Grafyn/releases"><img src="https://img.shields.io/github/downloads/WKJBryan/Grafyn/total?style=flat-square&color=orange" alt="Downloads"></a>
</p>

<p align="center">
  <a href="https://github.com/WKJBryan/Grafyn/releases/latest">Download</a> &middot;
  <a href="#features">Features</a> &middot;
  <a href="#how-grafyn-works">How It Works</a> &middot;
  <a href="#quick-start">Quick Start</a> &middot;
  <a href="#mcp-integration">MCP for Claude</a>
</p>

> **Grafyn is a local-first workspace for building a personal cognitive twin from notes, evidence, and AI-assisted reasoning.**

Grafyn is built for power users who want more than a note app and more than a chat box. It gives you a place to think in a multi-LLM canvas, turn that work into durable Markdown memory, curate what matters into canonical notes, and export structured corpora for personal model workflows.

The core workflow is simple: think in canvas -> save as evidence note -> discover links -> distill into atomic notes -> promote to canonical memory -> export structured corpora for personal model work.

Today, Grafyn provides the local-first note, graph, and export infrastructure for that process. It is not a finished autonomous digital twin. It is the workspace for building one deliberately.

> **Early development** — expect rough edges. Bug reports welcome via [Issues](https://github.com/WKJBryan/Grafyn/issues).

---

## Features

### Build Durable Memory
- **Markdown notes with `[[wikilinks]]`** and YAML frontmatter, compatible with Obsidian-style vault workflows
- **Note status workflow** with Draft, Evidence, and Canonical progression
- **Full-text search and graph-aware recall** for retrieving relevant context from your vault
- **Backlinks, outgoing links, and graph navigation** for understanding how ideas connect
- **Contradiction checks** to surface similar notes with conflicting status or tag signals

### Think in Canvas
- **Multi-LLM comparison** — send one prompt to GPT-4, Claude, Gemini, and 100+ other OpenRouter models side-by-side
- **Branching and debate** — compare follow-ups, explore alternatives, and let models critique each other
- **Pinned notes and semantic note context** so canvas sessions stay grounded in your existing memory
- **Smart web search** for prompts that benefit from live information
- **Save as Note** to turn a canvas session into an evidence note inside your durable memory system

### Curate a Personal Twin
- **Canvas exports become evidence notes** with canvas provenance attached
- **Auto link discovery on save** to connect new evidence notes into the graph
- **Manual distill on the note side** to extract atomic notes and hubs from larger evidence notes
- **`twin_domain: self | knowledge`** so canonical atomic notes can be routed intentionally
- **Note-first twin export** that writes canonical atomic notes into `self_*` and `knowledge_*` corpora
- **Separate evidence/session trace export** so raw traces stay distinct from curated training material
- **Groundwork for personal model workflows** — Grafyn already supports the curation/export loop for personal SLM work, and that loop is the foundation for a durable cognitive twin

### Extend and Integrate
- **Native Rust MCP server** bundled with the app for Claude Desktop
- **Conversation import** from ChatGPT, Claude, Grok, and Gemini
- **Local-first desktop architecture** — your vault, canvas sessions, traces, and exports stay on your machine

## How Grafyn Works

1. **Explore and compare ideas in Canvas** using multiple models, branching, debate, pinned notes, and optional web search.
2. **Save the session as an evidence note** so the work is no longer trapped in an ephemeral chat session.
3. **Auto-discover links and manually distill atomic notes** from the evidence note into clearer, reusable memory.
4. **Mark high-confidence notes canonical and assign `twin_domain`** so your curated memory becomes structured and intentional.
5. **Export note-based corpora and evidence traces** for personal model workflows while keeping raw evidence separate from approved memory.

## Quick Start

### Download

Grab the latest installer from [Releases](https://github.com/WKJBryan/Grafyn/releases/latest):

| Platform | File |
|----------|------|
| **Windows (64-bit)** | `Grafyn_*_x64-setup.exe` |
| **Windows (ARM)** | `Grafyn_*_arm64-setup.exe` |
| **macOS (Apple Silicon)** | `Grafyn_*_aarch64.dmg` |
| **Linux (Debian/Ubuntu)** | `grafyn_*_amd64.deb` |
| **Linux (Universal)** | `grafyn_*_amd64.AppImage` |

Grafyn auto-updates after installation.

### Build from Source

**Prerequisites:** Node.js 20+, Rust via [rustup](https://rustup.rs/), and [Tauri v1 dependencies](https://v1.tauri.app/v1/guides/getting-started/prerequisites).

```bash
cd frontend
npm install
node scripts/generate-icons.cjs    # first build only

npm run tauri:dev                   # dev mode with hot reload
npm run tauri:build                 # production build
```

### Configuration

On first launch, Grafyn walks you through setup:
1. **Vault path** — where your durable Markdown memory lives (default: `~/Documents/Grafyn/vault/`)
2. **OpenRouter API key** — used for canvas reasoning, distillation, link discovery, and related AI workflows ([get one here](https://openrouter.ai/keys))

All data stays on your machine. No account needed.

## MCP Integration

Connect Claude Desktop to your knowledge base:

1. Open Grafyn **Settings** and copy the MCP config snippet
2. Add it to your `claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "grafyn": {
      "command": "path/to/grafyn-mcp",
      "args": ["--vault", "path/to/vault", "--data", "path/to/data"]
    }
  }
}
```

The MCP server is a standalone Rust binary (`grafyn-mcp`) bundled with the installer. It shares the same vault and search index as the desktop app.

## Architecture

Single binary, no server — Tauri wraps a Vue 3 frontend with a Rust backend.

```
Tauri Desktop App
├── Vue 3 Frontend (WebView)
│   ├── Notes, graph, and search UI
│   ├── Multi-LLM Canvas
│   └── Settings, import, and twin export flows
├── Rust Backend
│   ├── Markdown knowledge store
│   ├── Search, graph, recall, and contradiction services
│   ├── Canvas session storage
│   ├── Twin trace and note-export pipeline
│   └── OpenRouter and MCP integration
├── grafyn-mcp (bundled MCP server)
└── ~/Documents/Grafyn/
    ├── vault/  (notes, wikilinks, note status, twin_domain)
    └── data/   (search index, chunk index, canvas sessions, twin traces/exports, feedback, and other app data)
```

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Frontend | Vue 3, Vite, Pinia, D3.js |
| Desktop | Tauri 1.8 |
| Search | Tantivy 0.22 |
| Graph | petgraph 0.6 |
| LLM | OpenRouter via reqwest |
| MCP | rmcp (stdio transport) |
| Updates | Cloudflare R2 + Workers |

## Contributing

1. Fork and create a feature branch
2. Make changes and add tests
3. Run `cargo test` and `npm run test:run`
4. Submit a pull request

See [CLAUDE.md](CLAUDE.md) for detailed architecture docs, IPC command reference, and CI pitfalls.
