# Fathom: Rules for Claude Code

Fathom is a desktop database client in Rust (egui) with LLM assistance. The roadmap is in `PLAN.md`. Work on one milestone at a time.

## Architecture (non-negotiable)
Clean Architecture in a Cargo workspace. Dependencies point inward: `ui-egui` → `client-core` → `application` → `ports` → `domain`. A front end reaches use cases only through `client-core`'s `Gateway`; `backend-local` implements it in-process; `protocol` + `server-http` serve it to remote front ends over WebSocket and `backend-remote` is the matching client (native and wasm) (token required, `Origin` checked, localhost by default). Integrations (`db-*`, `llm-*`, `export-*`, `storage-*`, `secrets-*`) implement the traits in `ports` and depend on `domain` + `ports` only, never on `application`. `sql-tools` is a pure toolkit beside `domain`. Only `apps/*` wires concrete types: `apps/wiring` registers every integration (each is a Cargo feature) and each shell (`apps/app` desktop, `apps/server` web/remote host, `apps/web` browser) starts its own front end or transport.

Directory layout (checked by the architecture test): `core/` (domain, ports, sql-tools, application), `integrations/{db,llm,export,storage,secrets}/<name>`, `ui/<name>` (`client-core` plus one crate per UI framework), `backends/<name>`, `apps/<name>`, `testing/`.

- `domain`: no I/O, no async runtime, no `sqlx`/`reqwest`/`egui`.
- `ports`: traits and plain data types that integrations implement (drivers, providers, repositories, secrets, export destinations/encoders), plus the registries. No use cases.
- `application`: use cases and prompt building; consumes `ports`. No concrete drivers, no UI.
- `client-core`: presenter state and behaviour, command/event messages, keymap model, the `Gateway` trait. No UI framework, no async runtime. A new front end (web, iced, ...) is a new `ui-<name>` crate that draws `client-core`'s presenter.
- Adapters never depend on each other. `ui-egui` never imports an adapter.
- New database = new `db-<name>` crate implementing `DatabaseDriver` + one registration line in `app`. If you need to edit `domain`, `application` or a UI crate to add a database, stop and ask.
- New LLM provider = new `llm-<name>` crate implementing `LlmProvider` + one registration line.

## Rules
- Run `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` before declaring work done.
- Errors: `thiserror` in library crates, `anyhow` only in `apps/*`. No `unwrap`/`expect` outside tests.
- Never block the UI thread. A front end talks to use cases only through `client-core`'s `Gateway` (command/event messages).
- Secrets (DB passwords, API keys) only through `SecretStore`. Never log or persist them. Use `secrecy::SecretString`.
- LLM-generated SQL is never executed automatically. It must go through `SqlSafetyGuard` and the user's explicit action.
- Local autocomplete (`CompleteSql`) must stay offline and synchronous. LLM inline suggestions are off by default and must send nothing while disabled.
- Send schema metadata to LLMs only. Row data only when the user opts in per request.
- Every new adapter must pass the shared contract suite in `testing/test-support`.
- Add tests with the code. Application tests use fakes, not real databases or networks.
- Prefer small, focused commits. Do not add dependencies without saying why.

## When unsure
Ask the user rather than guessing, especially for: public port signatures, new dependencies, schema or storage format changes, and anything affecting what data leaves the machine.
