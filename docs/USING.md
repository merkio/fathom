# Using Fathom

How the parts behave, in detail. The [README](../README.md) is the short version. It applies to
both desktop apps and the web app; where a server differs, [SERVER.md](SERVER.md) says so.

## Servers and databases

A connection is a server. The **Database** field is optional: it is only where the connection
starts (PostgreSQL falls back to the database named after the user, then `postgres`, then
`template1`).

- The explorer lists every database your credentials allow, empty ones included. **All databases**
  also shows system databases and ones you may not open. **Manage...** chooses which to show.
- The arrow beside a table unfolds it to its columns: name, type, whether it may be `NULL` and
  whether it is part of the primary key. Clicking the name opens the table in the editor.
- A database made by restoring a backup is added to what the explorer shows.
- Each editor tab is in one database, picked next to the connection name. **Set as default** makes
  it the one the connection starts in. A statement only ever runs in the database its tab shows.
- PostgreSQL sees one database per session, so expanding a database (or switching a tab to it)
  opens another session; **Close** in the database's menu ends it. MySQL, MariaDB and ClickHouse
  read all databases from one session, and running `USE name` on its own switches the tab.
- Switching a tab drops its result; staged row edits are only dropped after you confirm.
- Tabs that hold text are kept per connection (in the local SQLite file, like the query history)
  and come back when you connect again.

## Completion

Completion works on the schema already loaded. It never touches the network or the database.

- **Matching:** exact, then prefix, then the starts of words (`usad` and `ua` find `user_address`,
  `oi` finds `orderItems`), then letters in order. The matched letters are highlighted.
- **Context:** tables after `FROM`; columns of what is in view, through subqueries, derived tables,
  common table expressions and `UNION` arms; `alias.`, `schema.` and `schema.table.`; column lists,
  types after a cast, targets of `ALTER`, `DROP`, `TRUNCATE` and `CREATE INDEX`.
- **Joins:** after `JOIN`, whole `table alias ON ...` lines from foreign keys, and lower down from
  shared key column names.
- **More:** `INSERT INTO t` offers every column with a `VALUES` skeleton; `sel`, `selw`, `selc`,
  `ins`, `upd`, `del` and `cte` are snippets; Ctrl+Space right after `*` or `t.*` replaces it with
  the columns. Inside a call the signature shows, with the current argument.
- While the schema loads you still get keywords, functions and the names in the statement.

**Keys.** The popup opens while you type a name and after a `.`, or on request with Ctrl+Space. It
does not open in strings, comments or numbers, or right after a word you have finished.

- **Tab** accepts the highlighted row.
- **Enter is a new line**, unless you asked for a suggestion: you moved the highlight with the
  arrows, or opened the popup with Ctrl+Space and have not typed since.
- **Esc** closes the popup (or signature, or snippet) and you keep typing.
- In a snippet, **Tab** and **Shift+Tab** step through the placeholders. A name that appears twice
  is filled in twice.

**Unknown names.** Tables, columns and aliases that do not exist, and ambiguous columns, are
underlined in the statement at the cursor; hover for close names. Fathom stays silent when it cannot
be sure: the schema is loading, the script creates the table or changes the search path, a
function's columns are unknown, or the construct is not understood. Temporary tables created in the
session are known; ones created some other way (a trigger, a procedure) are not.

**Layout** (top right) or the command palette turns off the table aliases and the underlines.

## Editing rows

Results of a plain `SELECT` from one table that has a primary key can be edited in the grid:

- Double-click a cell to change it (type `NULL` to set NULL). Primary key cells are read-only, because rows are identified by them.
- Tick rows and press **Delete rows** to mark them for deletion.
- Nothing touches the database until you press **Review & apply**, read the list of changes and confirm. The grid is then reloaded from the database.
- If you have a transaction open in the tab (`BEGIN`, or `autocommit` off), applying does not commit it: the changes become part of it, all or nothing behind a savepoint, and Fathom tells you they are not committed yet. Your `COMMIT` or `ROLLBACK` decides.
- Right-click a cell to view its whole value (binary values as a hex dump), copy the cell or the
  row, or edit it; tick rows to copy them with their header.
- **Refresh** above the grid repeats plain reads only. A statement that writes (such as `DELETE ... RETURNING`), or that Fathom cannot understand, is run again only when you press Run.

Edits run as parameterised `UPDATE`/`DELETE` statements keyed by the full primary key. On PostgreSQL, MySQL/MariaDB and SQLite the whole batch runs in one transaction (or behind a savepoint in yours) and is rolled back unless every change affected exactly one row. ClickHouse has no transactions: changes run one by one as mutations and a failure leaves the earlier ones applied (the review dialog says so). Read-only connections never allow edits. Joins, aliases, expressions, `DISTINCT`, grouping and views are not editable.

## Saved queries

**Ctrl+S** (or **Save** next to Run) keeps the query in the editor under a name. Saved queries are
listed at the bottom of the sidebar and in the command palette (`Ctrl+K`); opening one puts it in
its own tab on the connection it was written for (or the current one) and never runs it. A dot on
the tab marks unsaved changes, and Ctrl+S updates the saved query in place ("Save query as..." in
the palette makes a copy). Names are unique, ignoring case. They are stored in Fathom's local
SQLite file (the first release with saved queries upgrades that file in place; nothing is lost).

## Exporting

**Export...** (or `Ctrl+Shift+E`) writes a result to a new file in one of your *storage
destinations*: a local folder, Amazon S3 or an S3-compatible service, or an SMB/NFS share that
your operating system has mounted. Formats: CSV, JSON, SQL (`INSERT` statements, never run by
Fathom) and Parquet.

- **What:** every row of the query (it is run again, without the grid's row limit), rows you
  ticked, or whole tables: right-click a table in the explorer (**Export...**), or
  Ctrl+click several first; each table becomes its own file.
- **Any size:** rows are streamed from the database to the destination, so memory use does not
  grow with the export. There is no row cap unless `max_rows` is set in `fathom.toml`; a
  truncated export says so.
- **Jobs:** an export has a connection of its own, so your tabs stay usable. Close the dialog and
  it keeps running; the header shows how many run, with progress and **Cancel**. Four run at
  once, further ones wait. Closing the connection or quitting cancels them.
- **Files:** an existing file is never overwritten, and a file appears under its name only when it
  is complete. A failed or cancelled export leaves nothing.
- **The same data as the tab.** Exporting a query runs it again. If the tab's session may hold
  something a new connection would not have (`SET`, `search_path`, a role, `USE`, temporary
  tables, variables, an open transaction, a change of data, or a call of a function Fathom does
  not know), the export of a query or a table runs **in the tab's session**: other queries of
  that session wait until it is done, and the job says so. If that session has changed or was
  closed since the results were shown, run the query again first. On PostgreSQL an open
  transaction is protected by a savepoint, so a cancelled or failed export does not abort it.
- **A statement that writes is never run again** (`DELETE ... RETURNING`, `INSERT ... RETURNING`,
  data-modifying `WITH`): only the rows on screen can be exported. A statement Fathom cannot
  parse runs again only if you tick **Execute this statement again**. A `SELECT` that calls a
  function with side effects counts as a read and does run again.
- **Parquet** takes column types from the database. If a value does not fit its column (possible
  in SQLite, where a column may hold anything), the export fails and names the column and row;
  nothing is converted silently. CSV and JSON take any value.

## Backup and restore

**Back up...** (on a server or database in the explorer, or in the palette) saves one or more
databases to a storage connection. **Restore a backup...** lists what a storage holds, restores
it, or deletes it. **Backup history** shows what was made from this computer. Backups and
restores run as jobs with progress and **Cancel**, like exports.

| Engine | How | Contents and tables |
|---|---|---|
| PostgreSQL | `pg_dump` custom format (default) or plain SQL; `pg_restore` / `psql` | all three; chosen tables |
| MySQL, MariaDB | `mysqldump` / `mariadb-dump` (matching the server), consistent snapshot, routines, triggers, events, gzip | all three; chosen tables |
| SQLite | its own online backup, gzip | full only |
| ClickHouse | definitions plus data over HTTP in one gzipped archive, in dependency order | all three; chosen tables |

- **Where:** `<folder>/<connection>/<database>/<UTC time>/` holds the data file and a
  `manifest.json` written last (engine, versions, database, scope, size, SHA-256; no host names,
  user names or secrets). Without a manifest a backup is incomplete and is not listed. Any Fathom
  install can restore what it finds in storage.
- **Fathom does not encrypt backups.** Protect the storage (S3 can encrypt on the server).
- **Restoring runs the SQL in the backup** with the connection's rights: only restore backups you
  trust. A hostile dump cannot run programs on your machine (`psql` runs in restricted mode, the
  `mysql` clients in binary mode with the sandbox), but it can do anything the database user can.
- **Into what:** a new database (default), or an existing empty one. Overwriting one that holds
  something needs its name typed, which is checked against the server just before anything
  changes. The whole file's checksum is verified first. Read-only connections refuse restores
  (backups are allowed), and system databases are never restored into (on PostgreSQL this
  includes `postgres`). Sessions of the tabs on an overwritten database are closed and opened
  again; on PostgreSQL other users' sessions on it are disconnected.
- **A failed or cancelled restore** says what it left behind; Fathom deletes nothing by itself.
- **Data only** loads into an existing database that already has the tables. Its triggers and
  materialized views run while loading (PostgreSQL switches triggers off when a superuser
  restores the custom format).
- **Not included:** PostgreSQL roles and tablespaces (owners and privileges are not restored
  unless you tick the option), MySQL users and grants, ClickHouse users. Chosen tables come
  without the types and functions they use. ClickHouse has **no snapshot across tables**.

### Client tools

PostgreSQL and MySQL/MariaDB backups need the database's client tools, found on `PATH` or set
under `[backup.tools]` in `fathom.toml` (see [`fathom.example.toml`](../fathom.example.toml)). A
tool may be a container command, so nothing has to be installed:

```toml
[backup.tools]
pg_dump = ["podman", "run", "--rm", "-i", "--init", "--network=host", "-e", "PGPASSWORD", "docker.io/library/postgres:18", "pg_dump"]
```

Use tools of the server's major version: `pg_dump` must not be older than the server, a dump
made or restored by a much newer tool may not load into an older server, and restoring a plain
SQL dump needs a `psql` with `\restrict` (13.22, 14.19, 15.14, 16.10, 17.6, 18 or later).

## Storage and SQL scripts

**Save to storage** writes the editor's text as a new `.sql` file to a destination; **Open from
storage** lists the `.sql` files there (including subfolders) and opens one in a new tab. Opening
never runs it. Files up to 1 MiB can be opened. Deleting a file asks for confirmation.

Add destinations in the app: **Storage connections** (sidebar link or `Ctrl+K`) → **+ Add**, choose
Local folder, SMB, NFS or S3, fill in the form, **Test connection**, **Save**. Settings are kept in
Fathom's database; access keys and passwords go only to the OS keychain and are never shown again
(leave a secret field empty when editing to keep it). SMB and NFS shares must be mounted by your
operating system; Fathom writes to the mount folder. You can also declare destinations in
`fathom.toml` (below); those appear in the dialog as read-only. Deleting a storage connection
made in the app asks first and removes its saved keys; the files stored there are not touched.

### Declaring destinations in a file (`fathom.toml`, optional)

1. Copy [`fathom.example.toml`](../fathom.example.toml) to `fathom.toml` in Fathom's data directory
   (Linux `~/.local/share/fathom`, macOS `~/Library/Application Support/fathom`, Windows
   `%APPDATA%\fathom\data`), or point `FATHOM_CONFIG` at it. The example documents every setting.
2. All adapters (`local`, `s3`, `smb`, `nfs`) are enabled by default. To turn some off, list the ones
   you want in `enabled`; the others are then unavailable, in the file and in the app.
3. Add one `[[export.destination]]` table per place you export to.
4. Credentials: write `{ env = "VAR" }` or `{ file = "/path" }` instead of the secret, or leave
   S3 keys out to use the standard AWS credential chain (environment variables, `~/.aws`, SSO, an
   instance role). Keys named `access_key_id`, `secret_access_key`, `session_token`, `password`
   and `token` are never logged or displayed.
5. Open **Storage connections** (command palette, `Ctrl+K`) and press **Test connection**.

A mistake in one destination never stops the app: that destination is skipped and the dialog
explains why. Without a file, exports go to a "Local exports" folder in your documents directory
(not on a server, see [SERVER.md](SERVER.md#what-a-server-does-not-allow)).

| Kind | Needs | Notes |
|---|---|---|
| `local` | `path` | Created if missing |
| `s3` | `bucket`, optional `region`, `prefix`, `endpoint`, `profile`, `sse`, `sse_kms_key_id`, keys | See the permissions below; an `endpoint` switches to path-style addressing for MinIO, R2 and similar |
| `smb`, `nfs` | `path` (the mount point) | Mount the share with your OS first; Fathom refuses to write if it is not mounted |

### S3 permissions and encryption

| Permission | Needed for |
|---|---|
| `s3:PutObject`, `s3:GetObject` | Every write and opening a script |
| `s3:AbortMultipartUpload` | Files over 8 MiB (sent in parts): removing what a failed or cancelled upload left |
| `s3:ListBucket` | Browsing for scripts. Without it AWS answers "forbidden" instead of "not found"; writes still work, deletes of missing files are not reported |
| `s3:DeleteObject` | Deleting a script; "Test connection" also removes its probe with it |
| `kms:GenerateDataKey`, `kms:Decrypt` | Only with `sse = "aws:kms"` |

**Server-side encryption** (`sse`): `AES256` or `aws:kms` (with an optional `sse_kms_key_id`),
also in the S3 form. Fathom does not encrypt files itself.

Add a bucket **lifecycle rule** that aborts incomplete multipart uploads: Fathom aborts its own,
but cannot if the process is killed. "Never overwrite" relies on conditional writes
(`If-None-Match`), which AWS and SeaweedFS apply atomically. An S3-compatible service that ignores
the condition is still checked before writing, but two writers finishing at the same moment could
then replace each other. In folders, a killed process can leave a `.fathom-partial-*` file, which
is never listed and can be deleted.

## Keyboard shortcuts

Every action has a default shortcut and can be given your own in the `[keys]` table of
`fathom.toml` (the same file as the storage destinations; see
[`fathom.example.toml`](../fathom.example.toml) for all action names, the default bindings and
examples):

```toml
[keys]
run_query = "F5"
save_query = ["Ctrl+S", "F2"]   # several combinations per action
export_data = "none"            # remove a shortcut
```

`Ctrl` means Control on Windows and Linux and Command on macOS. Open **Keyboard shortcuts** in the
command palette (`Ctrl+K`) to see what is in force, which shortcuts you changed, and any mistakes
in the table (unknown action, unknown key, two actions on one combination). Restart Fathom after
editing the file. Copy, paste and text-editing keys belong to your system.

## Connection options

Set in the connection dialog's **Advanced** box, one `key=value` per line.

| Database | Option | Meaning |
|---|---|---|
| PostgreSQL | `sslmode` | `disable`, `allow`, `prefer` (default), `require`, `verify-ca`, `verify-full` |
| PostgreSQL | `sslrootcert` | CA certificate file used to verify the server (needed for private CAs) |
| PostgreSQL | `sslcert`, `sslkey` | Client certificate and key (mutual TLS) |
| MySQL / MariaDB | `sslmode`, `sslrootcert`, `sslcert`, `sslkey` | Same meaning as for PostgreSQL (`verify-full` verifies the host name). Default `prefer` uses TLS when the server offers it. MySQL 8+ accounts using `caching_sha2_password` need TLS: with `sslmode=disable` the connection fails with an RSA error |
| ClickHouse | `secure=true` or `sslmode=require`/`verify-ca`/`verify-full` | Use HTTPS (port 8443 unless set). The certificate is always verified against the system's root store. Default: plain HTTP on port 8123 |
| SQLite | `mode=ro` | Open the file read-only |
| SQLite | `create=true` | Create the file if it does not exist (off: a typo is an error) |

For SQLite, put the file path in the **Database** field (Host and User are ignored).

ClickHouse is reached over its HTTP interface (port 8123). The user is `default` unless you set one. ClickHouse has no foreign keys, and `UPDATE`/`DELETE` run as background mutations that report no row count.

The **Read-only** checkbox blocks everything except plain reads before it reaches the database.
It is a syntactic check; for a hard guarantee also use a database user with read-only rights.
