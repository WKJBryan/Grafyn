//! Multi-LLM canvas: the `#[tauri::command]` surface for canvas sessions,
//! prompt streaming, model debates, and twin/note context assembly.
//!
//! Submodules:
//! - `shared` — model-routing helpers, the provider client (`ModelClient`),
//!   and the trace-append helper used by every command handler below.
//! - `context` — which notes and twin sources a prompt gets.
//! - `twin_prompt` — the text of the twin prompt, including the Simulation
//!   identity gate.
//! - `sealed_prediction` — the hidden prediction sealed before the choice.
//! - `streaming` — `send_prompt`, `add_models_to_tile`, `regenerate_response`
//!   and their per-model stream task helpers.
//! - `debate` — `start_debate`, `continue_debate`, and debate streaming.
//! - `session` — session CRUD, tile/node positions, viewport, auto-arrange,
//!   and note export.
//!
//! `main.rs`'s `generate_handler!` list resolves the commands via the glob
//! re-exports below.

mod shared;
pub(crate) use shared::has_local_answers;

mod working_memory;

mod context;

mod twin_prompt;

mod sealed_prediction;

mod shadow_predictions;

mod streaming;
pub use streaming::*;

mod debate;
pub use debate::*;

mod session;
pub use session::*;

#[cfg(test)]
pub(crate) mod test_support;
