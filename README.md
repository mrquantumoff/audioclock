# Audioclock

Audioclock is a native Linux desktop app for inspecting and managing PipeWire
and WirePlumber audio-quality settings: the graph sample rate and buffer size,
per-device bit depth and rate rules, and the stream resampler quality.

It is built with [`libcosmic`](https://github.com/pop-os/libcosmic) so it looks
and behaves natively inside the COSMIC desktop — following the system light/dark
theme and accent colour — and talks to PipeWire directly.

## What it does

- **Status** — a live, read-only view of the graph clock and every audio
  device, including the *actual* hardware rate/format read from ALSA procfs
  when a stream is open (so you can confirm a forced format really took hold).
- **Graph clock** — pick the default rate, the set of allowed rates, force a
  fixed rate, and set the buffer size (quantum). Apply **instantly** to the
  running graph, or save it to persist across reboots.
- **Devices** — per-device WirePlumber rules that force bit depth
  (S16/S24/S24_3/S32/F32), rate, and allowed rates.
- **Resampler** — the stream `resample.quality` (0–14).
- **Diagnostics** — validation warnings, foreign config that conflicts with
  Audioclock's keys, a one-click service restart, and the backup list.

## Two ways settings are applied

- **Live** (graph clock only): set on PipeWire's `settings` metadata, exactly
  like `pw-metadata -n settings 0 clock.force-rate 96000`. Instant, no restart,
  lost on reboot.
- **Persistent** (everything): generated drop-in fragments, then a service
  restart. Survives reboot.

## Safety model

Audioclock writes only app-owned files, and backs up anything it overwrites to
`~/.local/state/audioclock/backups/<timestamp>/` first:

- `~/.config/pipewire/pipewire.conf.d/60-audioclock-clock.conf`
- `~/.config/wireplumber/wireplumber.conf.d/60-audioclock-alsa.conf`
- `~/.config/pipewire/client.conf.d/60-audioclock-resample.conf`
- `~/.config/pipewire/pipewire-pulse.conf.d/60-audioclock-resample.conf`

The edited configuration itself is stored at
`~/.config/audioclock/config.toml`; the fragments are always regenerated from
it. Audioclock never rewrites config it does not own — conflicting foreign
settings are reported as diagnostics instead.

## Repository layout

A two-crate Rust workspace:

- `audioclock-core` — domain model, validation, fragment generation, conflict
  detection, and config load/save. Pure and side-effect-free; fully unit-tested.
- `audioclock-gui` — the `libcosmic` app, the PipeWire backend thread, and the
  filesystem/systemd integration.

## Development

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p audioclock-gui
```

The live PipeWire integration is behind the `real-pipewire` feature (on by
default). Disable it to build and run against an in-process mock backend — handy
for CI or machines without PipeWire:

```sh
cargo run -p audioclock-gui --no-default-features
```

## Runtime dependencies

PipeWire, WirePlumber 0.5+, ALSA procfs, and user `systemd` (for the managed
service restart). Building the default configuration additionally needs the
PipeWire development headers (`libpipewire-0.3` / `pipewire-devel`).

## License

Audioclock is licensed under the [MIT](LICENSE) license.
