//! Peckboard common-tools plugin (WASM / Extism).
//!
//! A grab-bag of general worker tools, provided to Peckboard as MCP tools via
//! the `mcp.tool.invoke` hook:
//!
//! - **math** — evaluate an arithmetic expression.
//! - **search_web** — search the public web (DuckDuckGo) and return ranked
//!   {title, url, snippet} results to find pages when you have no URL yet.
//! - **fetch_web** / **web_get_part** / **parse_web** — fetch a public web page
//!   into a stored *reference*, then read specific parts of it (lines / slice /
//!   search) so a big page never floods the agent's context; plus HTML→text
//!   parsing with title/heading/link extraction.
//! - **search_files** / **list_files** / **read_file** / **write_file** —
//!   search, read, and write files in the caller's project folder.
//! - **edit_file** — hash-guarded insert/update/delete edits addressed by
//!   line/column, so files are modified without resending their content.
//! - **file_outline** / **read_symbol** — deterministic (non-AI) parsers for
//!   Rust / TS·JS / Python / Go / Java·Kotlin / C·C++ that list a file's
//!   functions, classes, etc. and read one symbol's body, so agents don't
//!   have to pull whole files into context.
//! - **git** — run a read-only git subcommand in the project folder.
//! - **run_tests** — detect and run the project's test suite.
//! - **run_command** — run an arbitrary command, gated by interactive
//!   per-command user approval (Approve once / always / Deny).
//!
//! The capability boundaries (SSRF containment for fetch, the command
//! allowlist + folder-pinned cwd for exec, folder containment for file access)
//! are all enforced **host-side** in Peckboard core's host functions; this
//! plugin declares the matching permissions and shapes the tool I/O.
//!
//! ## Plugin interface
//!
//! Core expects four exports (`peckboard/src/plugin/manager.rs`):
//! - `manifest` — declares the hook handled and the MCP tools provided.
//! - `init` — called once on load with the plugin's config block; a no-op here.
//! - `handle` — called per hook with `{ "hook", "payload" }`; returns a Verdict.
//! - `shutdown` — teardown; a no-op here.

// The pure-logic modules (math, html parsing, chunking) carry unit tests run
// via `cargo test` on the host target, where the Extism/WASI FFI is absent. So
// the wasm-only entry points are gated below, and host-only dead code/imports
// (the tool dispatch reachable only from those entry points) are silenced —
// the wasm build stays strict.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code, unused_imports))]
// The manifest's `serde_json::json!` literal is large enough to exceed the
// default macro recursion limit.
#![recursion_limit = "256"]

mod cli;
mod edit;
mod exec_tools;
mod files;
mod host;
mod manifest;
mod math;
mod outline;
mod web;

use serde::Deserialize;

#[cfg(target_arch = "wasm32")]
mod entry {
    use super::*;
    use extism_pdk::*;

    #[plugin_fn]
    pub fn manifest() -> FnResult<String> {
        Ok(crate::manifest::manifest_json())
    }

    /// `init` — parse the operator config (e.g. `exec_allow` for run_command).
    #[plugin_fn]
    pub fn init(config: String) -> FnResult<String> {
        crate::cli::init_config(&config);
        Ok(serde_json::json!({ "ok": true }).to_string())
    }

    #[plugin_fn]
    pub fn shutdown() -> FnResult<String> {
        Ok(serde_json::json!({ "ok": true }).to_string())
    }

    #[plugin_fn]
    pub fn handle(input: String) -> FnResult<String> {
        let call: HookCall = serde_json::from_str(&input)?;
        match call.hook.as_str() {
            "mcp.tool.invoke" => Ok(handle_invoke(call.payload)),
            // Any other hook: this plugin has no opinion.
            _ => Ok(skip()),
        }
    }
}

/// The `{ "hook", "payload" }` envelope core passes to `handle`.
#[derive(Debug, Deserialize)]
struct HookCall {
    hook: String,
    #[serde(default)]
    payload: serde_json::Value,
}

/// Dispatch an `mcp.tool.invoke` to the right tool. A tool's `Err` becomes a
/// `Verdict::Cancel` (surfaced to the worker as an MCP tool error); an unknown
/// tool is also a Cancel. Success is a `Verdict::Allow` carrying the value.
fn handle_invoke(payload: serde_json::Value) -> String {
    let tool = payload
        .get("tool")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let args = payload
        .get("arguments")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    // The trusted caller context core hands the plugin; `run_command` keys its
    // per-command approvals to the caller's session.
    let session_id = payload
        .get("context")
        .and_then(|c| c.get("sessionId"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let result: Result<serde_json::Value, String> = match tool.as_str() {
        "math" => math::eval_tool(args),
        "search_web" => web::search_web_tool(args),
        "fetch_web" => web::fetch_web_tool(args),
        "web_get_part" => web::web_get_part_tool(args),
        "parse_web" => web::parse_web_tool(args),
        "search_files" => files::search_files_tool(args),
        "list_files" => files::list_files_tool(args),
        "read_file" => files::read_file_tool(args),
        "write_file" => files::write_file_tool(args),
        "edit_file" => edit::edit_file_tool(args),
        "file_outline" => outline::file_outline_tool(args),
        "read_symbol" => outline::read_symbol_tool(args),
        "git" => exec_tools::git_tool(args),
        "run_tests" => exec_tools::run_tests_tool(args),
        "run_command" => cli::run_command_tool(args, &session_id),
        other => return cancel(&format!("common-tools does not provide tool '{other}'")),
    };

    match result {
        Ok(value) => allow(value),
        Err(reason) => cancel(&reason),
    }
}

// ── Verdict helpers (mirror core's `Verdict` enum) ────────────────────

fn allow(value: serde_json::Value) -> String {
    serde_json::json!({ "verdict": "allow", "payload": value }).to_string()
}

fn cancel(reason: &str) -> String {
    serde_json::json!({ "verdict": "cancel", "reason": reason }).to_string()
}

fn skip() -> String {
    serde_json::json!({ "verdict": "skip" }).to_string()
}
