# Packaging

Native packages for Audioclock and the release automation that builds them.

## Layout

| Path | What it is |
| --- | --- |
| `dev.mrquantumoff.audioclock.desktop` | Desktop entry (shared by every package) |
| `dev.mrquantumoff.audioclock.metainfo.xml` | AppStream metadata |
| `dev.mrquantumoff.audioclock.svg` | App icon |
| `aur/audioclock/` | AUR **source** package (`PKGBUILD` + `.SRCINFO`) — builds from the release tarball |
| `aur/audioclock-bin/` | AUR **binary** package — repackages the released `.deb` |
| `appimage/build-appimage.sh` | AppImage builder |

The `.deb` and `.rpm` are defined by `[package.metadata.deb]` and
`[package.metadata.generate-rpm]` in `crates/audioclock-gui/Cargo.toml`.

> **Asset paths differ per tool.** cargo-deb resolves asset source paths
> relative to the crate directory (`crates/audioclock-gui`), so they are written
> `../../packaging/...`. cargo-generate-rpm resolves them relative to the
> directory it is invoked from (the workspace root), so they have no prefix.

## Building locally

```sh
# .deb  (needs: cargo-deb)
cargo deb -p audioclock-gui                      # -> target/debian/audioclock_<v>-1_amd64.deb

# .rpm  (needs: cargo-generate-rpm; Requires match the build host's distro)
cargo build --release --locked -p audioclock-gui
cargo generate-rpm -p crates/audioclock-gui      # -> target/generate-rpm/audioclock-<v>-1.x86_64.rpm

# AppImage  (downloads linuxdeploy on first run)
packaging/appimage/build-appimage.sh             # -> Audioclock-<v>-x86_64.AppImage
```

Build dependencies: a Rust toolchain, `clang` (PipeWire bindgen), and the
PipeWire / libxkbcommon / Wayland development headers.

## Release pipeline

`.github/workflows/release.yml` runs on a pushed `v*` tag (or manually via
*workflow_dispatch* with a tag input) and:

1. builds the `.deb` (Ubuntu 22.04), `.rpm` (Fedora container, so its Requires
   are RPM-distro-accurate), and AppImage (Ubuntu 22.04);
2. attaches all three to the GitHub release for the tag;
3. publishes both AUR packages — `audioclock` from the source tarball and
   `audioclock-bin` from the just-released `.deb`.

The workflow rewrites the `_ghrepo` and `pkgver` lines of each PKGBUILD from
`github.repository` and the tag, so the published packages always point at the
repo and version that cut the release regardless of the values committed here.

### Required secret

Publishing to the AUR needs an SSH key registered with your AUR account, stored
as the repository secret **`AUR_SSH_PRIVATE_KEY`**:

```sh
ssh-keygen -t ed25519 -f aur -C "aur@audioclock"   # add aur.pub to https://aur.archlinux.org account settings
gh secret set AUR_SSH_PRIVATE_KEY < aur            # (or paste in the repo's Settings -> Secrets)
```

On the first release the AUR packages are created automatically; later releases
update them. Everything else (release upload) uses the built-in `GITHUB_TOKEN`.
