#!/bin/sh
# Copies the licence files of every crate compiled into what is handed out, from cargo's
# registry, into <out>/rust/<crate>-<version>/. A crate that ships none says which licence it is
# under in its CRATE.txt; the usual texts are in <out>/rust/_texts/.
#
#   packaging/collect-licences.sh <out> <cargo tree arguments>...
#
# Each further argument is one `cargo tree` selection, for example "-p server" or
# "-p desktop --target x86_64-unknown-linux-gnu".
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out=$1/rust
shift
mkdir -p "$out/_texts"
cp "$here"/licences/*.txt "$out/_texts/"
registry=${CARGO_HOME:-$HOME/.cargo}/registry/src

for selection in "$@"; do
    # shellcheck disable=SC2086 # the selection is several arguments
    cargo tree --locked $selection -e normal --prefix none --format '{p}'
done | awk '{ print $1 "-" substr($2, 2) }' | sort -u | while read -r crate; do
    for dir in "$registry"/*/"$crate"; do
        # Crates of this workspace are not in the registry.
        [ -d "$dir" ] || continue
        mkdir -p "$out/$crate"
        # Fonts and icons compiled in have their licences one folder down.
        find "$dir" -maxdepth 2 -type f \( -iname 'LICENSE*' -o -iname 'LICENCE*' \
            -o -iname 'COPYING*' -o -iname 'NOTICE*' -o -iname 'UNLICENSE*' -o -iname 'OFL*' \
            -o -iname 'UFL*' -o -iname '*-license.txt' \) -exec cp {} "$out/$crate/" \;
        grep -E '^(license|authors|repository)' "$dir/Cargo.toml" >"$out/$crate/CRATE.txt" || true
    done
done
echo "licences of $(find "$out" -mindepth 1 -maxdepth 1 ! -name _texts | wc -l) crates"
