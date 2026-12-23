<p align="center">
  <img src="frontend/src-tauri/icons/icon.png" alt="Grafyn" width="128" height="128">
</p>

<h1 align="center">Grafyn</h1>

<p align="center">
  A local-first knowledge vault and multi-model AI canvas that captures the evidence for your personal digital twin.
  <br>
  <strong>Windows</strong> &middot; <strong>macOS</strong> &middot; <strong>Linux</strong>
</p>

<p align="center">
  <a href="https://github.com/WKJBryan/Grafyn/releases/latest"><img src="https://img.shields.io/github/v/release/WKJBryan/Grafyn?style=flat-square&color=blue" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-green?style=flat-square" alt="License: GPL-3.0"></a>
  <a href="https://github.com/WKJBryan/Grafyn/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/WKJBryan/Grafyn/test.yml?branch=main&style=flat-square&label=tests" alt="Tests"></a>
  <a href="https://github.com/WKJBryan/Grafyn/releases"><img src="https://img.shields.io/github/downloads/WKJBryan/Grafyn/total?style=flat-square&color=orange" alt="Downloads"></a>
</p>

<p align="center">
  <a href="#install">Install</a> &middot;
  <a href="#what-you-get">What You Get</a> &middot;
  <a href="#the-twin">The Twin</a> &middot;
  <a href="#privacy--your-data">Privacy</a> &middot;
  <a href="#project-status">Status</a> &middot;
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

---

**Grafyn is three things that feed each other:**

1. **A knowledge vault** — plain markdown notes with `[[wikilinks]]`, full-text search, and an auto-organized knowledge graph. Your files, on your disk, readable by anything.
2. **A multi-model canvas** — ask several AI models the same question side by side. Compare, branch, or run a moderated debate. Pull your notes in as context when you choose to.
3. **A twin evidence recorder** — as you work, Grafyn captures how you think: what you accept, reject, correct, and prefer. That evidence powers an experimental retrieval-based "digital twin" today, and exports cleanly for whatever you want to train tomorrow.

Everything runs on your machine. The only thing that ever leaves it is the prompt context you send to the AI models you choose.

> **Early development** — the vault and canvas are solid daily tools; the twin is an honest experiment. See [Project Status](#project-status) for exactly what's stable.

## Install

Download the latest installer from [Releases](https://github.com/WKJBryan/Grafyn/releases/latest):

| Platform | File |
|----------|------|
| Windows x64 | `Grafyn_*_x64-setup.exe` |
| Windows ARM64 | `Grafyn_*_arm64-setup.exe` |
| macOS Apple Silicon | `Grafyn_*_aarch64.dmg` |
| Linux Debian/Ubuntu | `grafyn_*_amd64.deb` |
| Linux Universal | `grafyn_*_amd64.AppImage` |

Grafyn auto-updates after installation.

**First run** walks you through two things:

1. **Vault path** — where your markdown notes live (default `~/Documents/Grafyn/vault/`). Point it at an existing folder of markdown and Grafyn indexes it.
2. **OpenRouter API key** — powers the canvas, note distillation, and twin answers. Optional if you only want the vault, or run models locally via [Ollama](https://ollama.com/) instead.

To build from source instead, see [CONTRIBUTING.md](CONTRIBUTING.md).

## What You Get

### A vault that organizes itself

Write markdown with `[[wikilinks]]`; Grafyn builds the backlink graph, full-text search (Tantivy), and a D3 graph view. Topic hubs are created and maintained automatically — broad clusters, not a folder per stray tag. A background service suggests links you missed.

Already have your thinking scattered across AI chats? **Import conversations** from ChatGPT, Claude, Grok, and Gemini exports — plus DOCX and PDF documents — as linked, searchable notes. Larger "container" notes can be distilled into focused atomic notes with a topic hub index.

### A canvas for working with many models at once

Send one prompt to multiple models (any OpenRouter model, or local Ollama models) and watch them stream side by side. Branch from any answer, add models to a comparison, or regenerate. A **debate** is moderated turn-taking: a chair model assigns sides and is not a participant, each speaker quotes one claim and attacks or concedes it, and the chair writes a recap without picking a winner. You record which side convinced you. Vault notes are included when you set the prompt's context mode to Vault Notes or Twin — keyword search boosted by your link graph — and you can pin notes you always want included. The prompt starts with no vault context. Sessions persist and export back into the vault as notes.

### Your notes, everywhere your AI agents are

Grafyn bundles `grafyn-mcp`, a native [MCP](https://modelcontextprotocol.io/) server, so Claude Desktop and other MCP clients can search, read, and write your vault directly. Settings generates the config snippet with your paths filled in:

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

It shares the vault and indexes with the app. While the app is running, notes saved through it are written to the vault and become searchable the next time the app window gets focus.

## The Twin

The long-term bet: the hardest part of a personal AI isn't the model — it's the evidence. Grafyn is built to capture that evidence as a side effect of work you're doing anyway.

As you use the canvas, feedback controls (`Matches Me`, `Not Me`, `Correct`, `Rank`, `Capture Insight`) become **evidence-linked records** of your facts, preferences, and reasoning patterns — specific claims you can trace back to the exact prompts and sessions that support them, never broad personality labels. A debate pick, ranking, `Matches Me` or `Not Me` with a typed reason is kept as a **learned case** (on a Decision tile it stays a record): a past choice in your exact words, which the twin uses only after you approve it. Passive signals (what you branch from, promote, export) are kept in an event log on your computer. You review everything in the **Twin Workspace** (`/twin`): endorse, reject, mark private or no-train.

What that enables today, all **experimental**:

- **Advisor mode** — a decision-support assistant grounded in your reviewed records and notes.
- **Simulation mode** — a first-person twin voice, gated behind an explicit Twin Identity setup (name, role, source boundaries), reasoning from your reviewed Constitution and evidence.
- **Decision Mirror** — sealed predictions of what you'd choose, recorded before you choose, so twin accuracy can be measured honestly later.

Records you mark `rejected`, `private`, or `no_train` are never used in live answers. Rejected records are kept only as negative evidence for export.

**Training happens outside Grafyn, by design.** The app's job is capture and export: reviewed records ship as clean JSONL bundles (approved / candidate / rejected splits) for whatever pipeline you point them at — RAG today, preference models or fine-tuning later. The accuracy machinery that would make twin answers trustworthy (embedding-based retrieval, calibrated confidence) is roadmap work, tracked openly in [TWIN_ACCURACY_ROADMAP.md](TWIN_ACCURACY_ROADMAP.md). The full design is in [TWIN_RAG_SPEC.md](TWIN_RAG_SPEC.md).

## Privacy & Your Data

- **Local-first, no hosted backend.** Notes, indexes, twin evidence, canvas sessions — all files on your disk. Delete the folder and it's gone.
- **What leaves your machine:** only the prompt context sent to the model runtime you configured (OpenRouter, or nothing external at all with Ollama). Optional web search is decided per prompt, and the dialog says whether this prompt will search before you send it.
- **Your API key** is stored in the OS keychain, not in config files.
- **Twin evidence is yours.** Nothing is trained on your data by Grafyn; exports exist so *you* can train elsewhere, on your terms.

## Project Status

| Area | Status |
|------|--------|
| Knowledge vault (notes, wikilinks, full-text search) | ✅ Stable |
| Knowledge graph + topic hub clustering | ✅ Stable |
| Multi-LLM Canvas with graph-aware note context | ✅ Stable |
| Conversation import (ChatGPT, Claude, Grok, Gemini) | ✅ Stable |
| Local model support via Ollama | ✅ Stable |
| Background link discovery | ✅ Stable |
| MCP server (`grafyn-mcp`) for Claude Desktop / Codex Desktop | ✅ Stable |
| Native RAG twin (Advisor + Simulation modes) | 🧪 Experimental |
| Twin Identity, Constitution, Decision Mirror | 🧪 Experimental |
| Twin evidence capture and review dashboard | 🧪 Experimental |
| Preference / ranking model from export bundles | 🔲 Not started |
| Local adapters or fine-tuning from reviewed evidence | 🔲 Not started |

Twin data capture and export are dependable today; twin *accuracy* is not yet a claim we make — see [TWIN_ACCURACY_ROADMAP.md](TWIN_ACCURACY_ROADMAP.md) for what's missing and in what order.

## Architecture

One desktop binary: Vue 3 frontend, Rust backend, local filesystem storage.

```text
Tauri Desktop App
├── Vue 3 Frontend        Notes · Graph · Canvas · Twin Workspace
├── Rust Backend          Knowledge store · Tantivy search · Graph index
│                         Canvas sessions · Twin evidence store · LLM runtimes
├── grafyn-mcp            Native MCP server (stdio) sharing the same vault
└── On disk               ~/Documents/Grafyn/vault (markdown) · Grafyn/data in the
                          OS local data folder (indexes, sessions, twin,
                          earlier versions of canvas notes)
```

| Layer | Technology |
|-------|------------|
| Frontend | Vue 3, Vite, Pinia, D3.js |
| Desktop | Tauri 2 |
| Backend | Rust |
| Search | Tantivy |
| LLM runtime | OpenRouter (reqwest) · Ollama for local models |
| MCP | rmcp over stdio |
| Updates | Cloudflare R2 + Workers |

Deeper architecture notes live in [CLAUDE.md](CLAUDE.md).

## Contributing

Contributions are welcome — the project has a full CI pipeline (tests, lint, multi-platform release smoke) and firm product rules around twin data ethics and local-first storage. Start with [CONTRIBUTING.md](CONTRIBUTING.md) for setup, test commands, and the rules that keep the twin honest.

## License

[GPL-3.0](LICENSE) — Grafyn is free software; improvements to it stay free.
