# Front-end parity

Every user-facing feature belongs in every front end. Update this table in the same pull request
as the feature. "-" means not built yet. The older egui browser build has what egui has, within a
server's limits, until the Vue web UI replaces it.

| Feature | egui | Vue web (N5) | GPUI (N6) |
|---|---|---|---|
| Connections: add, edit, test, delete | yes | yes | - |
| Connections declared in `fathom.toml`: read-only, mistakes explained | yes | yes | - |
| Offers only what a hosted server allows; says when typed secrets are kept in memory only | yes | yes | - |
| Databases of a server, per-tab database, save as default | yes | yes | - |
| Tabs come back on reconnect | yes | yes, also after a lost server connection | - |
| Explorer, visibility, filter | yes | yes | - |
| Editor, completion, inline suggestions | yes | yes, without inline suggestions | - |
| Completion popup: kinds, highlighted matches, details, loading hint, Enter/Tab/Esc rules | yes | yes | - |
| Joins, `*` expansion, aliases, `INSERT` skeleton, snippets with placeholders | yes | yes | - |
| Signature help | yes | yes | - |
| Unknown and ambiguous names underlined, with hover | yes | yes | - |
| Settings: table aliases, underlines | yes | yes | - |
| Results grid, row editing (also inside your own transaction), refresh of plain reads | yes | yes | - |
| Saved queries, history | yes | yes | - |
| Command palette | yes | - | - |
| Configurable keyboard shortcuts | yes | - (default keys for run, save, suggestions, review, marking rows) | - |
| Themes, layout toggles, resizable panels and columns | yes | yes | - |
| Long and binary values in a viewer; copy one cell | - | yes | - |
| AI assistant | yes | - | - |
| Storage connections (folders, SMB, NFS, S3 with server-side encryption) | yes | - | - |
| Export a query or ticked rows (CSV, JSON, SQL, Parquet), any size | yes | - | - |
| Export whole tables from the explorer | yes | - | - |
| Export jobs: progress, cancel, running in the background | yes | - | - |
| Jobs of an earlier page or another one are listed and can be cancelled (server) | yes (egui in the browser) | - | - |
| Save, browse, open and delete `.sql` scripts on storage | yes | - | - |
| Back up databases (full, schema, data; chosen tables; format) | yes | - | - |
| Restore a backup (new or existing database, review, typed confirmation, owners) | yes | - | - |
| Backups on a storage: list and delete | yes | - | - |
| Backup history | yes | - | - |
