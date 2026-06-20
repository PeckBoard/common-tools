//! `run_command` — a general CLI executor gated by per-command **user
//! approval**.
//!
//! Unlike `git` / `run_tests` (which only ever invoke a fixed allowlist), this
//! tool can run any program — but only after a permission check:
//!
//! 1. If the program is on the **operator allowlist** (the plugin's
//!    `config.exec_allow`) or has a persisted **"always" approval**, it runs
//!    immediately via `peckboard_exec_any`.
//! 2. Otherwise the tool emits an interactive prompt to the user
//!    (`peckboard_ask_user`: *Approve once / Approve always / Deny*) and
//!    returns `awaiting_approval` — the worker turn ends. When the user
//!    answers, the session resumes and the agent re-calls `run_command`; this
//!    time the tool reads the user's real answer (`peckboard_get_answer`) and
//!    runs the command, refuses it, or (for *always*) records a persisted
//!    grant keyed by program name.
//!
//! The pending request is correlated across the two calls by a key derived
//! from the caller's session + the exact command, so a re-call with the same
//! command finds its in-flight approval rather than prompting again.

use std::sync::Mutex;

use crate::host::{HostFn, call_host, gen_id, store_list};

/// Operator configuration parsed from the plugin's `config` block at `init`.
#[derive(Default)]
struct Config {
    /// Programs the operator pre-approves; `run_command` runs these without
    /// prompting (in addition to any the user later approves "always").
    exec_allow: Vec<String>,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

/// Document-store collections backing approvals.
const ALWAYS_COLLECTION: &str = "cli_always"; // key = program name
const PENDING_COLLECTION: &str = "cli_pending"; // key = pending correlation key

const APPROVE_ONCE: &str = "Approve once";
const APPROVE_ALWAYS: &str = "Approve always";
const DENY: &str = "Deny";

/// Parse and store the operator config (`{ "exec_allow": ["rg", ...] }`).
pub fn init_config(config_json: &str) {
    let trimmed = config_json.trim();
    let cfg = if trimmed.is_empty() || trimmed == "{}" {
        Config::default()
    } else {
        let v: serde_json::Value = serde_json::from_str(trimmed).unwrap_or(serde_json::Value::Null);
        let exec_allow = v
            .get("exec_allow")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Config { exec_allow }
    };
    *CONFIG.lock().unwrap() = Some(cfg);
}

fn operator_allows(program: &str) -> bool {
    CONFIG
        .lock()
        .unwrap()
        .as_ref()
        .map(|c| c.exec_allow.iter().any(|p| p == program))
        .unwrap_or(false)
}

pub fn run_command_tool(
    args: serde_json::Value,
    session_id: &str,
) -> Result<serde_json::Value, String> {
    let command = args
        .get("command")
        .and_then(|v| v.as_str())
        .ok_or("`command` (bare executable name) is required")?
        .trim()
        .to_string();
    if command.is_empty() {
        return Err("`command` is required".to_string());
    }
    let argv: Vec<String> = match args.get("args") {
        Some(serde_json::Value::Array(a)) => {
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                match x.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => return Err("each entry in `args` must be a string".to_string()),
                }
            }
            out
        }
        Some(serde_json::Value::Null) | None => Vec::new(),
        _ => return Err("`args` must be an array of strings".to_string()),
    };
    let timeout = args.get("timeout_secs").and_then(|v| v.as_u64());

    // 1. Pre-approved (operator allowlist or persisted "always") → run now.
    if operator_allows(&command) || always_approved(&command)? {
        return run_now(&command, &argv, timeout, "preapproved");
    }

    // 2. Interactive approval, correlated across the two-step flow.
    let key = pending_key(session_id, &command, &argv);
    match pending_token(&key)? {
        None => {
            // First call: ask the user, park a pending request, return.
            let token = gen_id();
            store_put(
                PENDING_COLLECTION,
                &key,
                serde_json::json!({ "token": token, "command": command, "args": argv }),
            )?;
            ask_user(&display(&command, &argv), &token)?;
            Ok(serde_json::json!({
                "status": "awaiting_approval",
                "command": display(&command, &argv),
                "message": format!(
                    "Asked the user to approve running `{}`. Their answer will resume this \
                     session; then re-call run_command with the same command to proceed.",
                    display(&command, &argv)
                ),
            }))
        }
        Some(token) => {
            // Re-call: read the user's real answer from core. A status other
            // than "answered" ("pending", or "unknown" during the brief window
            // before the asynchronously-emitted question event lands) means the
            // user hasn't decided yet — keep waiting, and never re-prompt (the
            // pending record is our proof we already asked).
            let ans = get_answer(&token)?;
            let status = ans.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status != "answered" {
                return Ok(serde_json::json!({
                    "status": "awaiting_approval",
                    "command": display(&command, &argv),
                    "message": "Still waiting for the user to approve this command.",
                }));
            }

            let rejected = ans
                .get("rejected")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let answer = ans.get("answer").and_then(|v| v.as_str()).unwrap_or("");
            // Consume the one-shot pending record now that it is decided, so a
            // later identical command prompts again (unless approved "always").
            clear_pending(&key)?;
            if rejected || answer == DENY {
                return Err(format!(
                    "the user denied running `{}`",
                    display(&command, &argv)
                ));
            }
            if answer.starts_with(APPROVE_ALWAYS) {
                store_put(
                    ALWAYS_COLLECTION,
                    &command,
                    serde_json::json!({ "approved": true }),
                )?;
                run_now(&command, &argv, timeout, "approved_always")
            } else if answer.starts_with(APPROVE_ONCE) {
                run_now(&command, &argv, timeout, "approved_once")
            } else {
                Err(format!(
                    "the user did not approve running `{}` (answer: {answer})",
                    display(&command, &argv)
                ))
            }
        }
    }
}

/// List programs with a persisted "always" approval (introspection helper).
#[allow(dead_code)]
pub fn always_approved_programs() -> Vec<String> {
    store_list(ALWAYS_COLLECTION).unwrap_or_default()
}

// ── helpers ───────────────────────────────────────────────────────────

fn run_now(
    command: &str,
    argv: &[String],
    timeout: Option<u64>,
    approved_via: &str,
) -> Result<serde_json::Value, String> {
    let mut req = serde_json::json!({ "command": command, "args": argv });
    if let Some(t) = timeout {
        req["timeout_secs"] = serde_json::json!(t);
    }
    let mut result = call_host(HostFn::ExecAny, &req)?;
    if let Some(obj) = result.as_object_mut() {
        obj.insert(
            "command".to_string(),
            serde_json::json!(display(command, argv)),
        );
        obj.insert("approved_via".to_string(), serde_json::json!(approved_via));
    }
    Ok(result)
}

fn always_approved(program: &str) -> Result<bool, String> {
    let v = call_host(
        HostFn::StoreGet,
        &serde_json::json!({ "collection": ALWAYS_COLLECTION, "key": program }),
    )?;
    Ok(v["value"]["approved"].as_bool().unwrap_or(false))
}

fn pending_token(key: &str) -> Result<Option<String>, String> {
    let v = call_host(
        HostFn::StoreGet,
        &serde_json::json!({ "collection": PENDING_COLLECTION, "key": key }),
    )?;
    Ok(v["value"]["token"].as_str().map(str::to_string))
}

fn clear_pending(key: &str) -> Result<(), String> {
    call_host(
        HostFn::StoreDelete,
        &serde_json::json!({ "collection": PENDING_COLLECTION, "key": key }),
    )?;
    Ok(())
}

fn store_put(collection: &str, key: &str, data: serde_json::Value) -> Result<(), String> {
    call_host(
        HostFn::StorePut,
        &serde_json::json!({ "collection": collection, "key": key, "data": data }),
    )?;
    Ok(())
}

fn ask_user(command_display: &str, token: &str) -> Result<(), String> {
    call_host(
        HostFn::AskUser,
        &serde_json::json!({
            "question": format!("Approve running this command?\n\n    {command_display}"),
            "options": [APPROVE_ONCE, APPROVE_ALWAYS, DENY],
            "token": token,
        }),
    )?;
    Ok(())
}

fn get_answer(token: &str) -> Result<serde_json::Value, String> {
    call_host(HostFn::GetAnswer, &serde_json::json!({ "token": token }))
}

/// A human-readable rendering of the command for prompts and output.
fn display(command: &str, argv: &[String]) -> String {
    if argv.is_empty() {
        command.to_string()
    } else {
        format!("{command} {}", argv.join(" "))
    }
}

/// Correlation key for an in-flight approval: the caller's session + the exact
/// command, hashed so it stays within the store's key-length limit. Approvals
/// are remembered per program name; this key only matches a *re-call of the
/// same command in the same session* to its pending prompt.
fn pending_key(session_id: &str, command: &str, argv: &[String]) -> String {
    let mut h = Fnv::new();
    h.write(session_id.as_bytes());
    h.write(&[0]);
    h.write(command.as_bytes());
    for a in argv {
        h.write(&[0]);
        h.write(a.as_bytes());
    }
    format!("{command}.{:016x}", h.finish())
}

/// FNV-1a 64-bit — a tiny, dependency-free hash for the correlation key.
struct Fnv(u64);
impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf29ce484222325)
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_key_is_stable_and_command_specific() {
        let a = pending_key("s1", "rg", &["foo".into()]);
        let b = pending_key("s1", "rg", &["foo".into()]);
        let c = pending_key("s1", "rg", &["bar".into()]);
        let d = pending_key("s2", "rg", &["foo".into()]);
        assert_eq!(a, b, "same inputs → same key");
        assert_ne!(a, c, "different args → different key");
        assert_ne!(a, d, "different session → different key");
        assert!(a.starts_with("rg."));
    }

    #[test]
    fn display_joins_argv() {
        assert_eq!(display("ls", &[]), "ls");
        assert_eq!(display("rg", &["-n".into(), "foo".into()]), "rg -n foo");
    }
}
