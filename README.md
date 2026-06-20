# PeckBoard Common Tools Plugin

A grab-bag of general-purpose worker tools for Peckboard, packaged as an
[Extism](https://extism.org) WASM plugin (Rust, compiled to
`wasm32-unknown-unknown`). Core loads the `.wasm` and dispatches MCP tool calls
to it; the plugin owns the tool I/O while core's host functions own the
security boundaries.

## MCP Tools

| Tool | What it does |
| ---- | ------------ |
| `math` | Evaluate an arithmetic expression (`+ - * / %`, `^`/`**`, parentheses, `pi`/`e`/`tau`, and functions like `sqrt`, `sin`, `ln`, `min`, `max`, `pow`). |
| `fetch_web` | Fetch a public `http(s)` URL (GET/HEAD) and **store the body**, returning a compact `reference` + preview instead of the whole page. |
| `web_get_part` | Read part of a stored page by `reference` — `info` (metadata), `lines`, `slice` (characters), or `search` (find a string). |
| `parse_web` | Convert HTML to readable text and extract title / headings / links; stores the cleaned text under its own reference. |
| `search_files` | Search project-file contents for a literal string or regex; returns path + line + text. |
| `list_files` | List files in the project folder (path + size), optionally filtered. |
| `read_file` | Read a UTF-8 text file from the project folder, optionally a line window. |
| `write_file` | Write (or append to) a file in the project folder; creates parent dirs by default. |
| `git` | Run a **read-only** git subcommand (`status`, `log`, `diff`, `show`, `blame`, …) in the project folder. Mutating subcommands are rejected. |
| `run_tests` | Detect (Cargo/npm/pytest/go/maven/gradle/rspec/phpunit) and run the project's test suite, or run an explicit `runner`. |
| `run_command` | Run an arbitrary command in the project folder, gated by **interactive per-command user approval** (see below). |

### The run_command approval flow

`run_command` can run any program, but only after a permission check. If the
program is on the operator allowlist (`config.exec_allow`) or was previously
approved **always**, it runs immediately. Otherwise the tool prompts the user
(**Approve once / Approve always / Deny**) and returns `awaiting_approval` — the
worker turn ends. When the user answers, the session resumes and the agent
re-calls `run_command`; the tool reads the user's **real** answer from core
(`peckboard_get_answer`, so the agent can't forge an approval), then runs the
command, refuses it, or records a persisted "always" grant (keyed by program
name). The pending request is correlated across the two calls by the caller's
session + the exact command.

### The fetch → reference → ask-for-parts flow

`fetch_web` deliberately does **not** dump a whole page into the agent's
context. It stores the body (chunked) in the plugin document store and returns a
`reference` plus a short preview. The agent then pulls only what it needs with
`web_get_part` (`lines` / `slice` / `search`). `parse_web` works the same way:
it returns the structure inline and a `text_reference` for the full cleaned
text.

## Security model — enforced by core, not the sandbox

The capability boundaries live in Peckboard core's host functions
(`peckboard/src/plugin/host.rs`), gated on the permissions this plugin
declares:

- **`http_fetch`** (`peckboard_http_fetch`) — only `http`/`https`, only
  `GET`/`HEAD`, the resolved IP is checked against private/loopback/link-local
  ranges and **pinned** (no DNS-rebinding), redirects are not followed (the
  `Location` is surfaced so the agent re-fetches a validated hop), body and
  time are capped.
- **`process_exec`** (`peckboard_exec`) — the executable must be on a fixed
  allowlist (git, package managers, build drivers, test runners), args are
  passed as an argv array (no shell), cwd is pinned to the caller's project
  folder, output is byte-capped, and the child is killed past a timeout. The
  `git` tool additionally restricts itself to read-only subcommands.
- **`process_exec_any`** (`peckboard_exec_any`) — runs *any* command (no
  allowlist) but still bare-name only, folder-pinned, output-capped, and timed
  out. Used only by `run_command`, behind the user-approval gate.
- **`ask_user`** (`peckboard_ask_user` / `peckboard_get_answer`) — emit a prompt
  to the caller's session (the same question-card UI as the worker `ask_user`
  tool, with a live broadcast) and read the user's real answer back on the
  resumed turn. Core is the source of truth, so an approval can't be forged.
- **`project_files_read`** (`peckboard_list_project_files` / `peckboard_read_file`)
  — read access contained to the caller's project folder (symlink-escape
  checked).
- **`project_files_write`** (`peckboard_write_file`) — write access contained to
  the caller's project folder (parent dir canonicalized + re-checked).
- **`data_store`** (`peckboard_store_*`) — the plugin's own namespaced document
  store, used to hold fetched/parsed pages and `run_command` approval records.

## Layout

```
src/lib.rs          Wasm entry points (manifest/init/handle/shutdown) + tool dispatch
src/manifest.rs     The manifest: hook, MCP tool schemas, permissions
src/host.rs         Host-function wrappers (peckboard_* via Extism) + entropy
src/math.rs         math: a self-contained expression evaluator
src/web.rs          fetch_web / web_get_part / parse_web + HTML→text + page store
src/files.rs        search_files / list_files / read_file / write_file
src/exec_tools.rs   git / run_tests
src/cli.rs          run_command + the interactive per-command approval flow
```

## Build

Requires Rust (edition 2024, ≥ 1.85) with the `wasm32-unknown-unknown` target.

```bash
./build.sh        # → target/wasm32-unknown-unknown/release/peckboard_common_tools_plugin.wasm
cargo test        # pure-logic unit tests (math, HTML parsing, chunking) on the host target
```

Drop the built `.wasm` into `<dataDir>/plugins/` (the plugin's config key is its
file stem) and (re)start Peckboard; approve it from the plugins UI. An
end-to-end test that drives the real wasm through every host capability lives in
the core repo at `tests/common_tools_plugin.rs`.
