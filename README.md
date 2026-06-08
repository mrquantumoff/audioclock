# Audioclock

Audioclock is a native Linux desktop utility for inspecting and managing PipeWire and WirePlumber audio clock and format settings.

## Repository layout

This repository is a Rust workspace:

- `audioclock-core`: domain types, validation, and clock rules.
- `audioclock-config`: generated PipeWire/WirePlumber config fragments, backups, conflict detection, and systemd service control.
- `audioclock-pipewire`: runtime backend API, registry models, and live PipeWire integration.
- `audioclock-gui`: GUI state and an `iced` shell.

## Safety model

Audioclock writes only app-owned user files:

- `~/.local/state/audioclock/backups/`
- `~/.config/pipewire/pipewire.conf.d/60-audioclock-clock.conf`
- `~/.config/wireplumber/wireplumber.conf.d/60-audioclock-alsa.conf`

It must not rewrite arbitrary user PipeWire or WirePlumber config. Existing conflicting settings are reported as diagnostics.

## Packaging metadata

App metadata uses the reverse-DNS identifier `dev.mrquantumoff.audioclock`:

- `packaging/dev.mrquantumoff.audioclock.metainfo.xml`
- `packaging/dev.mrquantumoff.audioclock.desktop`

## Development

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The GUI is built with `iced` by default. The live PipeWire integration is behind the `real-pipewire` feature (enabled by default):

```sh
cargo run -p audioclock-gui
cargo check -p audioclock-pipewire --no-default-features
```

Runtime dependencies for the full application are PipeWire, WirePlumber 0.5+, ALSA procfs, and user systemd for managed service restarts.

## License

Audioclock is licensed under the [MIT](LICENSE) license.
