//! FFI layer: the Peckboard core host functions this plugin calls, thin JSON
//! wrappers around them, and the WASI entropy helper used to mint page
//! reference ids.
//!
//! Every host function is JSON-string-in / JSON-string-out and returns an
//! `{"error": "..."}` envelope instead of trapping; [`call_host`] turns that
//! envelope into an `Err(String)` so tool code can use `?`.
//!
//! The actual FFI exists only on `wasm32` (the Extism host imports / WASI are
//! unavailable when the crate is built for the host to run its pure-logic unit
//! tests), so the real wrappers are gated to wasm and host builds get
//! `unimplemented!()` stubs the pure tests never reach.

/// Which host function a [`call_host`] targets.
pub enum HostFn {
    HttpFetch,
    Exec,
    ExecAny,
    AskUser,
    GetAnswer,
    ListProjectFiles,
    ReadFile,
    WriteFile,
    StorePut,
    StoreGet,
    StoreDelete,
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::HostFn;
    use extism_pdk::*;

    /// Data-access + capability host functions provided by Peckboard core
    /// (`peckboard/src/plugin/host.rs`). Each is gated on a manifest permission
    /// this plugin declares (see `manifest.rs`).
    #[host_fn]
    extern "ExtismHost" {
        fn peckboard_http_fetch(input: String) -> String;
        fn peckboard_exec(input: String) -> String;
        fn peckboard_exec_any(input: String) -> String;
        fn peckboard_ask_user(input: String) -> String;
        fn peckboard_get_answer(input: String) -> String;
        fn peckboard_list_project_files(input: String) -> String;
        fn peckboard_read_file(input: String) -> String;
        fn peckboard_write_file(input: String) -> String;
        fn peckboard_store_put(input: String) -> String;
        fn peckboard_store_get(input: String) -> String;
        fn peckboard_store_list(input: String) -> String;
        fn peckboard_store_delete(input: String) -> String;
    }

    /// Invoke a host function with a JSON value, parse its JSON reply, and
    /// surface an `{"error": ...}` envelope (or a trap) as `Err(String)`.
    pub fn call_host(
        which: HostFn,
        input: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let s = input.to_string();
        let out = unsafe {
            match which {
                HostFn::HttpFetch => peckboard_http_fetch(s),
                HostFn::Exec => peckboard_exec(s),
                HostFn::ExecAny => peckboard_exec_any(s),
                HostFn::AskUser => peckboard_ask_user(s),
                HostFn::GetAnswer => peckboard_get_answer(s),
                HostFn::ListProjectFiles => peckboard_list_project_files(s),
                HostFn::ReadFile => peckboard_read_file(s),
                HostFn::WriteFile => peckboard_write_file(s),
                HostFn::StorePut => peckboard_store_put(s),
                HostFn::StoreGet => peckboard_store_get(s),
                HostFn::StoreDelete => peckboard_store_delete(s),
            }
        }
        .map_err(|e| e.to_string())?;
        parse_envelope(&out)
    }

    pub fn store_list(collection: &str) -> Result<Vec<String>, String> {
        let out = unsafe {
            peckboard_store_list(serde_json::json!({ "collection": collection }).to_string())
        }
        .map_err(|e| e.to_string())?;
        let v = parse_envelope(&out)?;
        Ok(v["keys"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|k| k.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn parse_envelope(out: &str) -> Result<serde_json::Value, String> {
        let v: serde_json::Value =
            serde_json::from_str(out).map_err(|e| format!("host returned invalid json: {e}"))?;
        if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
            return Err(err.to_string());
        }
        Ok(v)
    }

    // WASI entropy the Extism host provides; the sandbox's only randomness.
    #[link(wasm_import_module = "wasi_snapshot_preview1")]
    unsafe extern "C" {
        fn random_get(buf: *mut u8, buf_len: usize) -> i32;
    }

    /// A random 128-bit lowercase-hex id (a stable, collision-free opaque id).
    pub fn gen_id() -> String {
        let mut bytes = [0u8; 16];
        // Safety: `random_get` writes exactly `buf_len` bytes into our buffer.
        let rc = unsafe { random_get(bytes.as_mut_ptr(), bytes.len()) };
        if rc != 0 {
            return "0000000000000000".to_string();
        }
        let mut s = String::with_capacity(32);
        use std::fmt::Write;
        for b in bytes {
            let _ = write!(s, "{b:02x}");
        }
        s
    }
}

// Host-target stubs so the crate links for `cargo test` (pure-logic tests only;
// these are never reached because no test calls a host-backed tool).
#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use super::HostFn;

    pub fn call_host(
        _which: HostFn,
        _input: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        unimplemented!("host calls are only available on wasm32")
    }

    pub fn store_list(_collection: &str) -> Result<Vec<String>, String> {
        unimplemented!("host calls are only available on wasm32")
    }

    pub fn gen_id() -> String {
        unimplemented!("entropy is only available on wasm32")
    }
}

pub use imp::{call_host, gen_id, store_list};
