//! Multi-LLM canvas: the `#[tauri::command]` surface for canvas sessions,
//! prompt streaming, model debates, and twin/note context assembly.
//!
//! Submodules:
//! - `shared` — model-routing helpers, the provider client (`ModelClient`),
//!   and the trace-append helper used by every command handler below.
//! - `context` — note/twin context-prompt assembly, including the twin
//!   Simulation identity gate.
//! - `streaming` — `send_prompt`, `add_models_to_tile`, `regenerate_response`
//!   and their per-model stream task helpers.
//! - `debate` — `start_debate`, `continue_debate`, and debate streaming.
//! - `session` — session CRUD, tile/node positions, viewport, auto-arrange,
//!   and note export.
//!
//! `main.rs`'s `generate_handler!` list resolves the commands via the glob
//! re-exports below.

mod shared;

mod working_memory;

mod context;

mod shadow_predictions;

mod streaming;
pub use streaming::*;

mod debate;
pub use debate::*;

mod session;
pub use session::*;

#[cfg(test)]
mod test_support;
