## Which file to take

| You want | Download |
|---|---|
| **The desktop app** | `fathom-@TAG@-<platform>` (`fathom-desktop`, on GPUI) |
| The fallback desktop app, if the first does not start on your machine | `fathom-egui-@TAG@-<platform>` (`fathom`, on egui) |
| The web UI, for a browser on this or another machine | `fathom-server-@TAG@-linux-x86_64` |

Platforms: `linux-x86_64`, `macos-aarch64` (Apple Silicon), `macos-x86_64` (Intel), `windows-x86_64`. Both desktop apps have the same features and share their data, so you can switch between them.

**The GPUI app is new in this release.** It has been tried on Linux with software rendering only, not on real graphics hardware; its macOS and Windows builds have not been run by anyone. If it misbehaves, take the egui one and please report it.

- **Linux:** built on Ubuntu 24.04 (glibc 2.39 or newer). The GPUI app needs Vulkan (a Vulkan driver and loader) and, for example on Debian/Ubuntu, `libvulkan1 mesa-vulkan-drivers libxkbcommon-x11-0 libxcb1 libwayland-client0 libfontconfig1`. The egui app needs OpenGL: `libgl1 libegl1 libxkbcommon-x11-0`. To install: `cp -r bin share ~/.local/`.
- **macOS:** the apps are not signed by a developer. Clear the quarantine flag before the first start: `xattr -dr com.apple.quarantine Fathom.app`.
- **Windows:** not code-signed, so SmartScreen warns on first run. The GPUI app needs Direct3D 11.
- **Server:** `FATHOM_WEB_DIR=web bin/fathom-server`, then open the address it prints. Read the README's security notes before letting anyone else reach it.
- **Upgrading from 0.2.0:** your data is upgraded in place on first start. After that, 0.2.0 refuses to open it: copy the data directory first if you may want to go back.

Backups of PostgreSQL and MySQL need the database's client tools (`pg_dump`, `mysqldump`); the README says which. Licences of everything compiled in are in each archive's `licences/`. Checksums are in `SHA256SUMS.txt`.

