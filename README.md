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
| `git` | Run a **read-only** git subcommand (`status`, `log`, `diff`, `show`, `blame`, …) in the project folder. Mutating subcommands are rejected. |
| `run_tests` | Detect (Cargo/npm/pytest/go/maven/gradle/rspec/phpunit) and run the project's test suite, or run an explicit `runner`. |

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
- **`project_files_read`** (`peckboard_list_project_files` / `peckboard_read_file`)
  — file access is contained to the caller's project folder (symlink-escape
  checked).
- **`data_store`** (`peckboard_store_*`) — the plugin's own namespaced document
  store, used to hold fetched/parsed pages.

## Layout

```
src/lib.rs          Wasm entry points (manifest/init/handle/shutdown) + tool dispatch
src/manifest.rs     The manifest: hook, MCP tool schemas, permissions
src/host.rs         Host-function wrappers (peckboard_* via Extism) + entropy
src/math.rs         math: a self-contained expression evaluator
src/web.rs          fetch_web / web_get_part / parse_web + HTML→text + page store
src/files.rs        search_files / list_files / read_file
src/exec_tools.rs   git / run_tests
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
