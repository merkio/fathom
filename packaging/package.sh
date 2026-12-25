#!/bin/sh
# Packs what `cargo build --release --target <target>` built into dist/, with the licences of
# everything compiled in. The release workflow runs it on every platform; it needs a POSIX shell
# (Git Bash on Windows, with 7z).
#
#   packaging/package.sh gpui|egui|server <tag> <platform> <target>
#
# `gpui` (fathom-desktop) is the main download, `egui` (fathom) the fallback, `server` is
# fathom-server with the web app, which must have been built into web/dist.
set -eu

flavour=$1
tag=$2
platform=$3
target=$4
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
built=${CARGO_TARGET_DIR:-target}/$target/release
exe=
case $platform in windows-*) exe=.exe ;; esac

case $flavour in
gpui)
    name=fathom-$tag-$platform
    binary=fathom-desktop
    crate=desktop
    title=Fathom
    entry=fathom.desktop
    bundle_id=io.github.merkio.fathom
    ;;
egui)
    name=fathom-egui-$tag-$platform
    binary=fathom
    crate=app
    title="Fathom (egui)"
    entry=fathom-egui.desktop
    bundle_id=io.github.merkio.fathom.egui
    ;;
server)
    name=fathom-server-$tag-$platform
    binary=fathom-server
    crate=server
    title=
    entry=
    ;;
*)
    echo "unknown flavour $flavour" >&2
    exit 2
    ;;
esac

out=dist/$name
rm -rf "$out"
mkdir -p "$out"
cp LICENSE README.md "$out/"

case $platform in
linux-*)
    mkdir -p "$out/bin"
    cp "$built/$binary" "$out/bin/"
    if [ -n "$entry" ]; then
        mkdir -p "$out/share/applications" "$out/share/icons/hicolor/scalable/apps"
        cp "packaging/linux/$entry" "$out/share/applications/"
        cp packaging/fathom.svg "$out/share/icons/hicolor/scalable/apps/"
    fi
    ;;
macos-*)
    contents="$out/$title.app/Contents"
    mkdir -p "$contents/MacOS" "$contents/Resources"
    cp "$built/$binary" "$contents/MacOS/"
    version=${tag#v}
    sed -e "s/@NAME@/$title/g" -e "s/@ID@/$bundle_id/g" -e "s/@EXECUTABLE@/$binary/g" \
        -e "s/@VERSION@/${version%%-*}/g" packaging/macos/Info.plist >"$contents/Info.plist"
    icons=$(mktemp -d)/fathom.iconset
    mkdir "$icons"
    for size in 16 32 128 256 512; do
        sips -z $size $size packaging/macos/icon-1024.png --out "$icons/icon_${size}x$size.png" >/dev/null
        sips -z $((size * 2)) $((size * 2)) packaging/macos/icon-1024.png \
            --out "$icons/icon_${size}x$size@2x.png" >/dev/null
    done
    iconutil -c icns "$icons" -o "$contents/Resources/fathom.icns"
    # Not a developer's signature: it only makes the bundle consistent, as Apple Silicon asks.
    codesign --force --deep --sign - "$out/$title.app"
    ;;
windows-*)
    cp "$built/$binary$exe" "$out/"
    ;;
esac

if [ "$flavour" = server ]; then
    if [ ! -f web/dist/index.html ]; then
        echo "build the web app first (web/dist)" >&2
        exit 1
    fi
    cp -r web/dist "$out/web"
    cp docs/CONTAINER.md "$out/"
    packaging/collect-licences.sh "$out/licences" "-p server --target $target" \
        "-p sql-wasm --target wasm32-unknown-unknown"
    node web/scripts/licences.mjs "$out/licences"
else
    packaging/collect-licences.sh "$out/licences" "-p $crate --target $target"
fi

case $platform in
windows-*)
    (cd dist && 7z a -bd "$name.zip" "$name" >/dev/null)
    echo "dist/$name.zip"
    ;;
*)
    tar czf "dist/$name.tar.gz" -C dist "$name"
    echo "dist/$name.tar.gz"
    ;;
esac
