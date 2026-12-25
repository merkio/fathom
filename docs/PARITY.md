# Front-end parity

Every user-facing feature belongs in every front end. Update this table in the same pull request
as the feature. "-" means not built yet. The Vue web UI works within a server's limits
(README, "What a server does not allow").

| Feature | egui | Vue web (N5) | GPUI (N6) |
|---|---|---|---|
| Connections: add, edit, test, delete (after a question) | yes | yes | - |
| Connections declared in `fathom.toml`: read-only, mistakes explained | yes | yes | - |
| Offers only what a hosted server allows; says when typed secrets are kept in memory only | yes | yes | - |
| Databases of a server, per-tab database, save as default | yes | yes | - |
| Tabs come back on reconnect | yes | yes, also after a lost server connection | - |
| Explorer, visibility, filter | yes | yes | - |
| Editor, completion, inline suggestions | yes | yes | - |
| Completion popup: kinds, highlighted matches, details, loading hint, Enter/Tab/Esc rules | yes | yes | - |
| Joins, `*` expansion, aliases, `INSERT` skeleton, snippets with placeholders | yes | yes | - |
| Signature help | yes | yes | - |
| Unknown and ambiguous names underlined, with hover | yes | yes | - |
| Settings: table aliases, underlines | yes | yes, also in a settings dialog | - |
| Results grid, row editing (also inside your own transaction), refresh of plain reads | yes | yes | - |
| Saved queries, history | yes | yes | - |
| Command palette | yes | yes | - |
| Configurable keyboard shortcuts, and a dialog that shows them | yes | yes, from the server's `[keys]`, with browser defaults | - |
| Themes, layout toggles, resizable panels and columns | yes | yes | - |
| Long and binary values in a viewer; copy one cell | yes | yes | - |
| AI assistant: providers, keys, models, the five tasks, streaming and stop, what is sent, rows on request | yes | yes | - |
| Storage connections (folders, SMB, NFS, S3 with server-side encryption) | yes | S3; folders never, SMB and NFS only declared (server limits) | - |
| Export a query or ticked rows (CSV, JSON, SQL, Parquet), any size | yes | yes, to a storage (no browser downloads) | - |
| Export whole tables from the explorer | yes | yes | - |
| Export jobs: progress, cancel, running in the background | yes | yes | - |
| Jobs of an earlier page or another one are listed and can be cancelled (server) | - (runs on this machine) | yes | - |
| Save, browse, open and delete `.sql` scripts on storage | yes | yes | - |
| Back up databases (full, schema, data; chosen tables; format) | yes | yes | - |
| Restore a backup (new or existing database, review, typed confirmation, owners) | yes | yes | - |
| Backups on a storage: list and delete | yes | yes | - |
| Backup history | yes | yes | - |
