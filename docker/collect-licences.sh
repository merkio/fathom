#!/bin/sh
# Copies the licence files of every crate that is compiled into fathom-server and sql-wasm,
# from cargo's registry, into <out>/rust/<crate>-<version>/.
set -eu

out=$1/rust
mkdir -p "$out"
registry=${CARGO_HOME:-$HOME/.cargo}/registry/src

{
    cargo tree --locked -p server -e normal --prefix none --format '{p}'
    cargo tree --locked -p sql-wasm --target wasm32-unknown-unknown -e normal --prefix none --format '{p}'
} | awk '{ print $1 "-" substr($2, 2) }' | sort -u | while read -r crate; do
    for dir in "$registry"/*/"$crate"; do
        # Crates of this workspace are not in the registry.
        [ -d "$dir" ] || continue
        mkdir -p "$out/$crate"
        find "$dir" -maxdepth 1 \( -iname 'LICENSE*' -o -iname 'LICENCE*' -o -iname 'COPYING*' \
            -o -iname 'NOTICE*' -o -iname 'UNLICENSE*' \) -exec cp -r {} "$out/$crate/" \;
        # A crate without such a file still says which licence it is under.
        grep -E '^(license|authors|repository)' "$dir/Cargo.toml" >"$out/$crate/CRATE.txt" || true
    done
done
echo "licences of $(find "$out" -mindepth 1 -maxdepth 1 | wc -l) crates"
