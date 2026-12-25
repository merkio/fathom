# Fathom: Rules for Claude Code

Fathom is a desktop database client in Rust (egui) with LLM assistance. The roadmap is in `PLAN.md` (Part 2 is current; its milestones are done). Work on one milestone or change at a time.

## Architecture (non-negotiable)
Clean Architecture in a Cargo workspace. Dependencies point inward: `ui-egui` / `ui-gpui` → `client-core` → `application` → `ports` → `domain`. A front end reaches use cases only through `client-core`'s `Gateway`; `backend-local` implements it in-process; `protocol` + `server-http` serve it to remote front ends over WebSocket and `backend-remote` is the matching native client (token required, `Origin` checked, localhost by default). Integrations (`db-*`, `llm-*`, `export-*`, `storage-*`, `secrets-*`, `tool-*`) implement the traits in `ports` and depend on `domain` + `ports` only, never on `application`. `sql-tools` is a pure toolkit beside `domain`. Only `apps/*` wires concrete types: `apps/wiring` registers every integration (each is a Cargo feature) and each shell (`apps/app` egui desktop, `apps/desktop` GPUI desktop, `apps/server` web/remote host) starts its own front end or transport. `apps/sql-wasm` is `sql-tools` for JavaScript, so `sql-tools` and `domain` must compile to WebAssembly; `client-core` need not. The container image is the root `Dockerfile`, with its example and smoke test in `docker/`.

Directory layout (checked by the architecture test): `core/` (domain, ports, sql-tools, application), `integrations/{db,llm,export,storage,secrets,tools}/<name>`, `ui/<name>` (`client-core` plus one crate per UI framework), `backends/<name>`, `apps/<name>`, `testing/`. The Vue web UI is `web/` (pnpm, not a Cargo crate); `packaging/` holds what a release packs.

- `domain`: no I/O, no async runtime, no `sqlx`/`reqwest`/`egui`.
- `ports`: traits and plain data types that integrations implement (drivers, providers, repositories, secrets, file storage, export encoders), plus the registries. No use cases.
- `application`: use cases and prompt building; consumes `ports`. No concrete drivers, no UI.
- `client-core`: presenter state and behaviour, command/event messages, keymap model, the `Gateway` trait. No UI framework, no async runtime. A new front end (iced, ...) is a new `ui-<name>` crate that draws `client-core`'s presenter.
- The Vue web UI (from milestone N5) is the one front end that does not use `client-core`: it speaks the `protocol` messages directly, with TypeScript types generated from Rust. Behaviour worth sharing belongs in use cases or `sql-tools`, not in a front end. Its stores (`web/src/stores`) port the presenter's rules: a change to a rule in `client-core` is made there too, with its test.
- Adapters never depend on each other. `ui-egui` and `ui-gpui` never import an adapter.
- New database = new `db-<name>` crate implementing `DatabaseDriver` + one registration line in `app`. If you need to edit `domain`, `application` or a UI crate to add a database, stop and ask.
- Backups are a port of their own (`BackupEngine`), implemented in each `db-*` crate and registered beside the driver in `apps/wiring`. Restore rules (checksum first, typed confirmation checked against the server, read-only refusal) live in the use case, never only in a front end.
- Other programs run only through the `ToolRunner` port: no shell, secrets only in the environment, names never as options. Which program runs comes from `fathom.toml` or `PATH`, never from a front end or the wire.
- New LLM provider = new `llm-<name>` crate implementing `LlmProvider` + one registration line.

## Rules
- The GPUI crates (`ui-gpui`, `desktop`) are outside `default-members`: they are built only with `--workspace` or `-p`, need Rust 1.101 and the Linux packages in `docs/DEVELOPMENT.md`, and have their own CI job. Keep GPUI out of every other crate.
- gpui-kit's in-process driver gives control of the window to whoever can set an environment variable: only `apps/desktop`'s `ui-driver` feature (tests) may enable it, never a release build (checked by `testing/test-support/tests/release.rs` and the release workflow). Nothing enables `driver-in-release`.
- A release that changes stored data adds a fixture written by it to `apps/wiring/tests` (see `upgrade.rs`).
- Run `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` before declaring work done. A change to `web/`, `sql-wasm` or the protocol also needs `pnpm lint`, `pnpm typecheck`, `pnpm test` and `pnpm e2e` in `web/` (`docs/DEVELOPMENT.md`, "Tests").
- Errors: `thiserror` in library crates, `anyhow` only in `apps/*`. No `unwrap`/`expect` outside tests.
- Every user-facing feature exists in every front end. It is done when `docs/PARITY.md` says so for all of them; a front end that is not built yet is marked as such there.
- What a hosted server refuses its front ends is decided in one place, `application::policy::Policy`. A new command, setting or option that could reach the server's files, programs, environment or credentials gets a rule there and a raw-message test in `apps/server/tests/hosted.rs`.
- A change to a message bumps `protocol::VERSION` and regenerates the TypeScript types and fixtures (`FATHOM_UPDATE=1 cargo test -p protocol`). 64-bit data is written as text (`domain::wire`).
- Never block the UI thread. A front end talks to use cases only through `client-core`'s `Gateway` (command/event messages).
- Secrets (DB passwords, API keys) only through `SecretStore`. Never log or persist them. Use `secrecy::SecretString`.
- LLM-generated SQL is never executed automatically. It must go through `SqlSafetyGuard` and the user's explicit action.
- Local autocomplete (`CompleteSql`, over `sql_tools::Engine`) must stay offline and synchronous, and `sql-tools` compiles to WebAssembly: no I/O, threads or platform code. The schema is indexed once per load, never per keystroke. LLM inline suggestions are off by default and must send nothing while disabled.
- Send schema metadata to LLMs only. Row data only when the user opts in per request.
- Every new adapter must pass the shared contract suite in `testing/test-support`.
- Rows leave a database through `DbSession::stream` and files through `FileStorage`, both in pieces: nothing on the export path may hold a whole result or file in memory.
- Storage adapters never overwrite, show a file only when it is complete and leave nothing behind on failure. Only an explicit, confirmed user action deletes.
- Add tests with the code. Application tests use fakes, not real databases or networks.
- Prefer small, focused commits. Do not add dependencies without saying why.

## When unsure
Ask the user rather than guessing, especially for: public port signatures, new dependencies, schema or storage format changes, and anything affecting what data leaves the machine.
