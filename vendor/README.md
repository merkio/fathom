# vendor

`gpui_platform_web` is an empty stand-in, patched in by the workspace's `Cargo.toml`.

The real crate (GPUI's web backend, only compiled for WebAssembly) requires
`unicode-properties = "=0.1.3"`, while egui's text crate (`epaint`) requires `^0.1.5`. Cargo
resolves one lock file for every target, so the two front ends could not live in one workspace.
`gpui-kit` names the crate even though Fathom never builds GPUI for the web, so replacing it
changes nothing that is compiled. Remove the patch when GPUI drops the exact requirement.
