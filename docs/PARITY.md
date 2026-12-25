# Front-end parity

Every user-facing feature belongs in every front end. Update this table in the same pull request
as the feature. "-" means not built yet.

| Feature | egui | Vue web (N5) | GPUI (N6) |
|---|---|---|---|
| Connections: add, edit, test, delete | yes | - | - |
| Databases of a server, per-tab database, save as default | yes | - | - |
| Tabs come back on reconnect | yes | - | - |
| Explorer, visibility, filter | yes | - | - |
| Editor, completion, inline suggestions | yes | - | - |
| Completion popup: kinds, highlighted matches, details, loading hint, Enter/Tab/Esc rules | yes | - | - |
| Joins, `*` expansion, aliases, `INSERT` skeleton, snippets with placeholders | yes | - | - |
| Signature help | yes | - | - |
| Unknown and ambiguous names underlined, with hover | yes | - | - |
| Settings: table aliases, underlines | yes | - | - |
| Results grid, row editing (also inside your own transaction), refresh of plain reads | yes | - | - |
| Saved queries, history, command palette | yes | - | - |
| AI assistant | yes | - | - |
| Storage connections (folders, SMB, NFS, S3 with server-side encryption) | yes | - | - |
| Export a query or ticked rows (CSV, JSON, SQL, Parquet), any size | yes | - | - |
| Export whole tables from the explorer | yes | - | - |
| Export jobs: progress, cancel, running in the background | yes | - | - |
| Save, browse, open and delete `.sql` scripts on storage | yes | - | - |
| Back up databases (full, schema, data; chosen tables; format) | yes | - | - |
| Restore a backup (new or existing database, review, typed confirmation, owners) | yes | - | - |
| Backups on a storage: list and delete | yes | - | - |
| Backup history | yes | - | - |
