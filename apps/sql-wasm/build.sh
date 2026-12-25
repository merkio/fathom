#!/bin/sh
# Builds the `sql-tools` WebAssembly module for JavaScript into apps/sql-wasm/pkg.
#
# Needs the `wasm32-unknown-unknown` target and the `wasm-bindgen` command line tool of exactly
# the version pinned in Cargo.toml (WASM_BINDGEN names one that is not on PATH). The compiler
# optimises for size; binaryen's `wasm-opt` is not run, as it made the compressed download
# larger.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
bindgen=${WASM_BINDGEN:-wasm-bindgen}

pinned=$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' "$here/Cargo.toml")
found=$("$bindgen" --version | cut -d' ' -f2)
if [ "$found" != "$pinned" ]; then
    echo "wasm-bindgen $pinned is needed, $bindgen is $found" >&2
    exit 1
fi

cd "$root"
cargo build -p sql-wasm --profile wasm-release --target wasm32-unknown-unknown --locked
rm -rf "$here/pkg"
"$bindgen" --target web --remove-name-section --remove-producers-section --out-dir "$here/pkg" \
    "${CARGO_TARGET_DIR:-$root/target}/wasm32-unknown-unknown/wasm-release/sql_wasm.wasm"

# The output is ES modules.
echo '{ "type": "module" }' >"$here/pkg/package.json"
module="$here/pkg/sql_wasm_bg.wasm"
echo "sql_wasm_bg.wasm: $(wc -c <"$module") bytes, $(gzip -9 -c "$module" | wc -c) gzipped"
