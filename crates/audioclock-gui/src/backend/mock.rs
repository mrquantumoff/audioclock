//! An in-process fake backend (used when `real-pipewire` is disabled).
//!
//! It emits a couple of canned devices and a plausible settings map, and
//! reflects `SetSettings` commands back into that map so the live-apply UI path
//! can be exercised without PipeWire. This is what lets the GUI build and run in
//! CI and on non-Linux dev machines.

use super::{
    BackendEvent, Command, CommandSender, DeviceInfo, EventSender, LiveSettings, Snapshot,
};
use std::collections::BTreeMap;

fn canned_devices() -> Vec<DeviceInfo> {
    vec![
        DeviceInfo {
            id: 40,
            node_name: "alsa_output.usb-Focusrite_Scarlett_2i2-00.pro-output-0".to_owned(),
            description: "Scarlett 2i2 USB".to_owned(),
            media_class: "Audio/Sink".to_owned(),
            alsa_card: Some(1),
        },
        DeviceInfo {
            id: 41,
            node_name: "alsa_output.pci-0000_00_1f.3.analog-stereo".to_owned(),
            description: "Built-in Analog Stereo".to_owned(),
            media_class: "Audio/Sink".to_owned(),
            alsa_card: Some(0),
        },
    ]
}

fn initial_settings() -> BTreeMap<String, String> {
    [
        ("clock.rate", "48000"),
        ("clock.quantum", "1024"),
        ("clock.min-quantum", "32"),
        ("clock.max-quantum", "8192"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

fn snapshot(settings: &BTreeMap<String, String>) -> Snapshot {
    Snapshot {
        devices: canned_devices(),
        settings: LiveSettings {
            values: settings.clone(),
        },
    }
}

/// Spawn the mock backend thread. Signature-compatible with the real
/// [`super::pipewire::spawn`].
pub fn spawn(events: EventSender) -> CommandSender {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<Command>();

    std::thread::Builder::new()
        .name("audioclock-mock".to_owned())
        .spawn(move || {
            let mut settings = initial_settings();
            let _ = events.unbounded_send(BackendEvent::Snapshot(snapshot(&settings)));

            while let Ok(command) = cmd_rx.recv() {
                match command {
                    Command::Terminate => break,
                    Command::Refresh => {
                        let _ = events.unbounded_send(BackendEvent::Snapshot(snapshot(&settings)));
                    }
                    Command::SetSettings(pairs) => {
                        for (key, value) in pairs {
                            match value {
                                Some(value) => {
                                    settings.insert(key, value);
                                }
                                None => {
                                    settings.remove(&key);
                                }
                            }
                        }
                        // Forcing a rate is reflected in the live rate, matching
                        // how PipeWire echoes clock.force-rate into clock.rate.
                        if let Some(forced) = settings.get("clock.force-rate").cloned()
                            && forced != "0"
                        {
                            settings.insert("clock.rate".to_owned(), forced);
                        }
                        let _ = events.unbounded_send(BackendEvent::Snapshot(snapshot(&settings)));
                    }
                }
            }
        })
        .expect("spawn mock backend thread");

    CommandSender::new(move |command| {
        let _ = cmd_tx.send(command);
    })
}
