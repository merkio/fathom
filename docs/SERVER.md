# The server and the web app

`fathom-server` runs the same application behind a WebSocket and serves the web app.

## Running it

From a release archive, unpacked: `FATHOM_WEB_DIR=web bin/fathom-server`. From source, the server alone:

```sh
cargo run -p server            # http://127.0.0.1:8787/#token=<printed once on stderr>
```

To use it from a browser, build the web app and let the server serve it (see
[DEVELOPMENT.md](DEVELOPMENT.md#build-from-source) for what the build needs):

```sh
apps/sql-wasm/build.sh
(cd web && pnpm install --frozen-lockfile && pnpm build)
FATHOM_WEB_DIR=web/dist cargo run -p server
```

Open the printed address. The page takes the token from `#token=`, removes it from the address bar
and keeps it for that browser tab only (`sessionStorage`); opened without one, it asks. See
[The web app](#the-web-app).

Or use the container image, which holds the server, the web app and the database tools:
[CONTAINER.md](CONTAINER.md).

It listens on localhost only and refuses other addresses unless `FATHOM_SERVER_ALLOW_REMOTE=1`
(the connection is plain text and carries database passwords: put TLS in front). Every front end
must present the access token (`FATHOM_SERVER_TOKEN`, or `FATHOM_SERVER_TOKEN_FILE` naming a
file that holds it; without either a random one is made and printed once; a token you give is never
printed), and browsers must come
from the server's own origin. Wrong tokens from one address are answered ever more slowly (behind
a reverse proxy, that is the proxy's address). Until its token is accepted a connection may send
one message of at most 16 KiB, and only 64 such connections (16 from one address) may wait at
once. `GET /healthz` answers `ok` without a token, and `fathom-server
healthcheck` asks it, for containers. Files are served with a strict Content-Security-Policy, `nosniff`, no framing,
compression, and caching by name (hashed assets for good, pages never).

## The web app

A Vue app in [`web/`](../web) with what the desktop app has, within a server's limits
([PARITY.md](PARITY.md)): connections, the explorer, tabs, the editor with the same
completion, signature help, snippets and underlines (`sql-tools` compiled to WebAssembly, so
nothing is sent while you type), the result grid with row editing, history, saved queries;
storage connections (S3, and what `fathom.toml` declares), exports, `.sql` scripts, backup and
restore, jobs with progress and cancel; the AI assistant and inline suggestions; the command
palette, keyboard shortcuts, settings, and light, dark and system themes.

It follows the desktop's rules: SQL only runs in the database its tab shows, staged edits are
dropped only after you agree, and Refresh repeats plain reads only. When the connection to the
server is lost it says so, reconnects, and opens again what was open. **Nothing is run again**: a
statement that was running is shown as of unknown outcome. Passwords typed in a browser are lost
when the server restarts, so those connections wait until you enter them again.

| Keys | |
|---|---|
| Ctrl/Cmd+Enter, Ctrl/Cmd+Shift+Enter, Ctrl/Cmd+S | run, review staged row changes, save the query |
| Ctrl/Cmd+K, Ctrl/Cmd+Shift+E, Ctrl/Cmd+I | command palette, export the results, ask the AI |
| Alt+Shift+1, Alt+Shift+2, Alt+Shift+H | explorer, results, history and AI panel (the desktop's Ctrl+1, Ctrl+2 and Ctrl+H belong to the browser) |
| Ctrl/Cmd+Shift+F, Ctrl/Cmd+Shift+L | focus mode, reset the layout |
| Ctrl+Space (Option+Space on macOS), Tab, Enter, Esc | suggestions, as on the desktop ([Completion](USING.md#completion)); Tab also accepts an inline one. Esc then Tab leaves the editor |
| Explorer | arrows, Enter, a letter to jump, Shift+F10 for the menu; Ctrl/Cmd+click or Shift+Space picks tables to export together |
| Results | arrows, Space ticks, Enter edits or shows a value, Alt+Enter shows it, Ctrl/Cmd+C copies, Delete marks ticked rows, Alt+Left/Right resizes the column |
| Query tabs | arrows, Delete closes |

`[keys]` in the server's `fathom.toml` changes them, with the desktop's action names; the
"Keyboard shortcuts" dialog shows what is in force and what is wrong in the file.

Panel sizes are kept by the browser; the theme and which panels show are kept on the server, like
the desktop's. Every browser tab keeps its own editor tabs in memory and writes them to the server,
so with two tabs on the same connection the one that wrote last is restored.

## What a server does not allow

A server's files, programs and credentials are not for its front ends. Whatever a front end
sends, also a hand-written message:

- **Storage:** only `s3` connections can be added, edited or tested, with their own access keys
  (not the server's AWS credential chain) and no AWS `profile`. `nfs` and `smb` work only when
  declared in `fathom.toml`. Local folders never, also when declared or saved earlier, and there
  is no default "Local exports" folder.
- **No SQLite:** it is not offered, and saved SQLite connections are refused.
- **No files or sockets:** `sslrootcert`, `sslcert`, `sslkey` and other options that name files,
  and hosts that are paths, are refused. Declared connections may use them.
- **No ambient passwords:** a connection without a password does not pick up the server's
  `PGPASSWORD` or password files.
- **Nothing of the server user's own for the backup tools:** `pg_dump`, `pg_restore` and `psql`
  get no certificate, key, CA, password or service file and no Kerberos ticket that the
  connection does not name (`sslmode=verify-full` checks against the system's roots;
  `verify-ca` needs a CA named in a declared connection). The MySQL and MariaDB clients get no
  login file, ticket or Oracle Cloud key.
- `[backup.tools]` is read from the file only.

The desktop app has none of these limits. A server **can** be told to connect to any host and
port the server reaches (that is what a database client does), so give the token only to people
who may do that.

## Declared connections

`[[connection]]` tables in `fathom.toml` declare connections for the server and the desktop app,
with passwords as a value, `{ env = ... }` or `{ file = ... }`. They have the same id on every
start, cannot be edited in the app, and their passwords are never stored, logged or sent to a
front end. See [`fathom.example.toml`](../fathom.example.toml). Without an OS keychain (the usual
case on a server), passwords and keys typed in a front end are kept in memory only, and the front
end says so.

## Jobs on a server

Exports, backups and restores belong to the server: reloading or closing the page does not stop
them, and the next connection is shown the running and recently finished ones (the last 50, until
the server restarts) and can cancel them. The exception is an export that must run in a tab's own
session (see [Exporting](USING.md#exporting)): it ends with that session and says so. Closing a
connection in the app still cancels its jobs once no page has it open. Stopping the server
cancels all jobs.
