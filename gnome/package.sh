#!/usr/bin/env bash
# Packs release builds of the app and of Meron's core, both built already, as
# dist/meron-gnome-linux-<arch>.tar.gz and .AppImage, with what updates them:
# latest.json for the app itself (see src/updates.rs), a .zsync for AppImage
# tools.
#
# Neither holds libraries: they use the system's GTK, libadwaita and WebKitGTK.
# A bundled WebKitGTK looks for its helper processes where the distribution it
# came from keeps them, so it would work only there.
set -euo pipefail

cd "$(dirname "$0")"
meron=${MERON_DIR:-../../meron}
id=jp.nonbili.meron.gnome

# The app goes by the major and minor version of the Meron it is built with.
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
follows=$(sed -n 's/.*"productVersion": *"\(.*\)".*/\1/p' "$meron/desktop/wails.json")
if [[ ${version%.*} != "${follows%.*}" ]]; then
    echo "package.sh: version $version in Cargo.toml doesn't follow Meron $follows" >&2
    exit 1
fi

case $(uname -m) in
x86_64) arch=amd64 ;;
*)
    echo "package.sh: no AppImage tools are pinned for $(uname -m)" >&2
    exit 1
    ;;
esac

# fetch URL SHA256 FILE
fetch() {
    if ! sha256sum --quiet -c <<<"$2  $3" >/dev/null 2>&1; then
        curl -fsSL -o "$3" "$1"
        sha256sum --quiet -c <<<"$2  $3"
    fi
}

name=meron-gnome-linux-$arch
mkdir -p dist/tools
work=$(mktemp -d -p dist)
trap 'rm -rf "$work"' EXIT

tree=$work/$name
./install.sh "$PWD/$tree"
strip --strip-unneeded "$tree/bin/meron-gnome" "$tree/libexec/meron-core"
install -Dm644 ../LICENSE "$tree/share/licenses/meron-gnome/LICENSE"
# Tells the app that it may replace this copy; the AppImage goes without.
mark=share/meron-gnome/tarball
install -Dm644 /dev/null "$tree/$mark"
tar -C "$work" --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"

github=https://github.com/AppImage
fetch "$github/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage" \
    ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 dist/tools/appimagetool
fetch "$github/type2-runtime/releases/download/20251108/runtime-x86_64" \
    2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d dist/tools/runtime
chmod +x dist/tools/appimagetool

dir=$work/AppDir
mkdir "$dir"
cp -a "$tree" "$dir/usr"
rm -r "$dir/usr/${mark%/*}"
ln -s usr/bin/meron-gnome "$dir/AppRun"
ln -s "usr/share/applications/$id.desktop" "$dir/$id.desktop"
ln -s "usr/share/icons/hicolor/512x512/apps/$id.png" "$dir/$id.png"
ln -s "$id.png" "$dir/.DirIcon"
# Extracts itself where FUSE is missing, as in containers.
ARCH=x86_64 VERSION=$version APPIMAGE_EXTRACT_AND_RUN=1 dist/tools/appimagetool \
    --runtime-file dist/tools/runtime \
    --updateinformation "gh-releases-zsync|nonbili|meron-lab|latest|$name.AppImage.zsync" \
    "$dir" "dist/$name.AppImage"
# It is left in the working directory.
mv "$name.AppImage.zsync" dist/

# asset FILE, for the manifest
asset() {
    printf '{"url": "%s/%s", "sha256": "%s", "size": %s}' \
        "https://github.com/nonbili/meron-lab/releases/download/gnome/v$version" "$1" \
        "$(sha256sum "dist/$1" | cut -d' ' -f1)" "$(stat -c %s "dist/$1")"
}
cat >dist/latest.json <<END
{
  "version": "$version",
  "pubDate": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "platforms": {
    "linux-$arch": {
      "appimage": $(asset "$name.AppImage"),
      "tarball": $(asset "$name.tar.gz")
    }
  }
}
END

(cd dist && sha256sum "$name.tar.gz" "$name.AppImage" >"$name.sha256" && cat "$name.sha256")
