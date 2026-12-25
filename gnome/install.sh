#!/usr/bin/env bash
# Installs release builds of the app and of Meron's core, both built already,
# under a prefix: ./install.sh [PREFIX], ~/.local unless given. Packages can
# set DESTDIR, which goes before the prefix.
set -euo pipefail

cd "$(dirname "$0")"
meron=${MERON_DIR:-../../meron}
to=${DESTDIR:-}${1:-$HOME/.local}
id=jp.nonbili.meron.gnome
app=${CARGO_TARGET_DIR:-target}/release/meron-gnome
core=${MERON_CORE_BIN:-$meron/meron-core/target/release/meron-core}

for built in "$app" "$core"; do
    if [[ ! -x $built ]]; then
        echo "install.sh: $built is missing: build it with cargo build --release first" >&2
        exit 1
    fi
done

install -Dm755 "$app" "$to/bin/meron-gnome"
install -Dm755 "$core" "$to/libexec/meron-core"
install -Dm644 "data/$id.desktop" "$to/share/applications/$id.desktop"
install -Dm644 "data/$id.metainfo.xml" "$to/share/metainfo/$id.metainfo.xml"
install -Dm644 "$meron/metadata/flatpak/jp.nonbili.meron.png" \
    "$to/share/icons/hicolor/512x512/apps/$id.png"
