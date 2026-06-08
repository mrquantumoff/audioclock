# Audioclock

Audioclock is a native Linux desktop utility for inspecting and managing PipeWire and WirePlumber audio clock and format settings.

This repository is currently scaffolded as a Rust workspace:

- `audioclock-core`: domain types, validation, profile serialization, and diffs.
- `audioclock-config`: generated user config fragments, backups, and conflict detection.
- `audioclock-pipewire`: runtime backend API and PipeWire integration surface.
- `audioclock-gui`: GUI state and an opt-in `iced` shell.

## Safety model

Audioclock writes only app-owned user files:

- `~/.config/audioclock/config.toml`
- `~/.local/state/audioclock/backups/`
- `~/.config/pipewire/pipewire.conf.d/60-audioclock-clock.conf`
- `~/.config/wireplumber/wireplumber.conf.d/60-audioclock-alsa.conf`

It must not rewrite arbitrary user PipeWire or WirePlumber config. Existing conflicting settings are reported as diagnostics.

## Development

```sh
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

The GUI is built with `iced` by default. The live PipeWire integration is still feature-gated while it matures:

```sh
cargo run -p audioclock-gui
cargo check -p audioclock-pipewire --features real-pipewire
```

Runtime dependencies for the full application are PipeWire, WirePlumber 0.5+, ALSA procfs, and user systemd for managed service restarts.
