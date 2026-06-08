# AGENTS.md

## Commands

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p audioclock-core          # single crate
```

CI runs `fmt -> clippy -> test` in that order; clippy uses `-D warnings`.

## Workspace layout

- `audioclock-core` — domain types, validation, profile diffs (no I/O)
- `audioclock-config` — profile storage, generated PipeWire/WirePlumber config fragments, backups, systemd service control
- `audioclock-pipewire` — `AudioBackend` trait, registry models, `MemoryBackend` for tests; live PipeWire connection is behind `real-pipewire` feature
- `audioclock-gui` — `iced` GUI shell, app state reducer, depends on `real-pipewire`

## Feature gates

`real-pipewire` in `audioclock-pipewire` gates live PipeWire FFI (`pipewire-sys` bindings) and is enabled by default. Disable it for offline or sandboxed builds:

```sh
cargo clippy -p audioclock-pipewire --no-default-features
```

## Constraints

- `unsafe_code = "forbid"` at workspace level — no unsafe blocks anywhere.
- Clippy: `all` + `pedantic` warn; `module_name_repetitions`, `must_use_candidate`, `missing_errors_doc` allowed.
- MSRV 1.96, edition 2024. `rustfmt.toml` sets `max_width = 100`.
- Tests use `pretty_assertions` and `tempfile::TempDir` for filesystem isolation.

## Safety model

The app writes only to app-owned user paths (`~/.config/audioclock/`, `~/.local/state/audioclock/`, and specific `60-audioclock-*.conf` fragments under `pipewire.conf.d` / `wireplumber.conf.d`). Never rewrite arbitrary user PipeWire/WirePlumber config.
