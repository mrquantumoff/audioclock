#!/usr/bin/env bash
# Build an Audioclock AppImage from the release binary.
#
# Unlike Flatpak, an AppImage keeps full host access, which this app needs: it
# drives the host PipeWire/WirePlumber services, shells out to `systemctl`, and
# reads ALSA procfs. So the only bundling concern is shared libraries. The
# binary dlopens the Wayland/GL/Vulkan client libs at runtime (they are not
# DT_NEEDED), so linuxdeploy does not bundle them — they resolve from the host,
# which is what we want for a GPU/display client. libpipewire IS linked, but we
# deliberately exclude it so the AppImage talks to the host's PipeWire client
# library, matching the running daemon.
#
# Usage: packaging/appimage/build-appimage.sh
# Honors: VERSION (default: workspace version), ARCH (default: x86_64).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"

# ARCH selects the linuxdeploy binaries below and is read by appimagetool to
# embed the matching AppImage runtime, so it must be exported.
export ARCH="${ARCH:-x86_64}"
if [[ -z "${VERSION:-}" ]]; then
    VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
fi
echo "Building Audioclock ${VERSION} AppImage (${ARCH})"

bin="target/release/audioclock-gui"
if [[ ! -x "$bin" ]]; then
    cargo build --release --locked -p audioclock-gui
fi

work="target/appimage"
appdir="$work/AppDir"
tools="$work/tools"
rm -rf "$appdir"
mkdir -p "$appdir" "$tools"

install -Dm755 "$bin" "$appdir/usr/bin/audioclock-gui"
install -Dm644 packaging/dev.mrquantumoff.audioclock.desktop \
    "$appdir/usr/share/applications/dev.mrquantumoff.audioclock.desktop"
install -Dm644 packaging/dev.mrquantumoff.audioclock.metainfo.xml \
    "$appdir/usr/share/metainfo/dev.mrquantumoff.audioclock.metainfo.xml"
install -Dm644 packaging/dev.mrquantumoff.audioclock.svg \
    "$appdir/usr/share/icons/hicolor/scalable/apps/dev.mrquantumoff.audioclock.svg"

# Fetch linuxdeploy and its AppImage-output plugin (cached across runs).
base="https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous"
plugin_base="https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous"
fetch() { # url dest
    [[ -x "$2" ]] || { curl -fsSL -o "$2" "$1"; chmod +x "$2"; }
}
fetch "$base/linuxdeploy-${ARCH}.AppImage" "$tools/linuxdeploy-${ARCH}.AppImage"
fetch "$plugin_base/linuxdeploy-plugin-appimage-${ARCH}.AppImage" \
    "$tools/linuxdeploy-plugin-appimage-${ARCH}.AppImage"

# Run without FUSE (CI runners/containers usually lack it), for the tools and
# every nested AppImage they spawn.
export APPIMAGE_EXTRACT_AND_RUN=1
export PATH="$root/$tools:$PATH"
export OUTPUT="Audioclock-${VERSION}-${ARCH}.AppImage"
export LINUXDEPLOY_OUTPUT_VERSION="$VERSION"

"$tools/linuxdeploy-${ARCH}.AppImage" \
    --appdir "$appdir" \
    --desktop-file "$appdir/usr/share/applications/dev.mrquantumoff.audioclock.desktop" \
    --icon-file packaging/dev.mrquantumoff.audioclock.svg \
    --icon-filename dev.mrquantumoff.audioclock \
    --executable "$bin" \
    --exclude-library "libpipewire-0.3.so*" \
    --output appimage

echo "Wrote ${OUTPUT}"
