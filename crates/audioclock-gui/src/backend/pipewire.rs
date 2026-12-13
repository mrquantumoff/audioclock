//! The real PipeWire integration (feature `real-pipewire`).
//!
//! Everything in this file runs on the backend thread. The objects here are
//! `!Send`, held in `Rc<RefCell<..>>` and mutated from the loop's callbacks; do
//! not attempt to move any of them off this thread.
//!
//! If PipeWire restarts (either externally or via the app's "Restart audio
//! services" button), the loop detects the core disconnect, notifies the GUI,
//! and automatically reconnects.

use super::{
    BackendEvent, Command, CommandSender, DeviceInfo, EventSender, LiveSettings, SETTINGS_SUBJECT,
    Snapshot,
};
use pipewire as pw;
use pw::metadata::{Metadata, MetadataListener};
use pw::spa;
use pw::types::ObjectType;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The `metadata.name` of the graph-wide settings object we read and write.
const SETTINGS_METADATA_NAME: &str = "settings";

/// Mutable state shared between the loop's callbacks. Single-threaded: only the
/// backend thread ever touches it, so `RefCell` (not a mutex) is correct.
struct Shared {
    devices: BTreeMap<u32, DeviceInfo>,
    settings: BTreeMap<String, String>,
    /// The bound `settings` metadata proxy, once discovered — the write handle
    /// for live applies.
    metadata: Option<Metadata>,
    /// Held only to keep the listener registered; never read directly.
    #[allow(dead_code)]
    metadata_listener: Option<MetadataListener>,
    /// Global id of the metadata object, to detect its removal.
    metadata_id: Option<u32>,
    events: EventSender,
}

impl Shared {
    /// Push the current state to the GUI. A send failure means the GUI is gone;
    /// the caller should stop the loop.
    fn emit(&self) -> Result<(), ()> {
        let snapshot = Snapshot {
            devices: self.devices.values().cloned().collect(),
            settings: LiveSettings {
                values: self.settings.clone(),
            },
        };
        self.events
            .unbounded_send(BackendEvent::Snapshot(snapshot))
            .map_err(|_| ())
    }
}

/// Push a snapshot; if the GUI is gone (send failed), quit the loop so the
/// thread can exit. Callers each hold their own [`pw::main_loop::MainLoopWeak`]
/// because it is not `Clone`.
fn emit_or_quit(shared: &RefCell<Shared>, main_loop: &pw::main_loop::MainLoopWeak) {
    if shared.borrow().emit().is_err()
        && let Some(ml) = main_loop.upgrade()
    {
        ml.quit();
    }
}

/// Parse the ALSA card index out of a node's properties, if present.
///
/// PipeWire exposes it as `api.alsa.card` (a plain integer) on ALSA nodes; we
/// use it to line the node up with `/proc/asound/card<N>`.
fn alsa_card_of(props: &spa::utils::dict::DictRef) -> Option<u32> {
    props
        .get("api.alsa.card")
        .and_then(|v| v.trim().parse().ok())
}

/// Build a [`DeviceInfo`] from a node's registry properties, or `None` if this
/// node is not an audio sink/source we care about.
fn device_from_props(id: u32, props: &spa::utils::dict::DictRef) -> Option<DeviceInfo> {
    let media_class = props.get("media.class")?;
    if !(media_class.starts_with("Audio/Sink") || media_class.starts_with("Audio/Source")) {
        return None;
    }
    let node_name = props.get("node.name")?.to_owned();
    let description = props
        .get("node.description")
        .map_or_else(|| node_name.clone(), str::to_owned);
    Some(DeviceInfo {
        id,
        node_name,
        description,
        media_class: media_class.to_owned(),
        alsa_card: alsa_card_of(props),
    })
}

/// Spawn the backend thread and return a handle for sending it commands.
///
/// `events` is the GUI-side sender the loop pushes snapshots and errors into.
/// The returned [`CommandSender`] is cloneable and `Send`; dropping every clone
/// does not stop the loop — send [`Command::Terminate`] for that.
pub fn spawn(events: EventSender) -> CommandSender {
    let active_tx: Arc<Mutex<Option<pw::channel::Sender<Command>>>> = Arc::new(Mutex::new(None));
    let terminated = Arc::new(AtomicBool::new(false));

    let thread_tx = active_tx.clone();
    let thread_terminated = terminated.clone();

    std::thread::Builder::new()
        .name("audioclock-pipewire".to_owned())
        .spawn(move || {
            pw::init();

            while !thread_terminated.load(Ordering::SeqCst) && !events.is_closed() {
                let (cmd_tx, cmd_rx) = pw::channel::channel::<Command>();
                if let Ok(mut guard) = thread_tx.lock() {
                    *guard = Some(cmd_tx);
                }

                let outcome = run_once(&events, cmd_rx, &thread_terminated);

                if let Ok(mut guard) = thread_tx.lock() {
                    *guard = None;
                }

                if thread_terminated.load(Ordering::SeqCst) || events.is_closed() {
                    break;
                }

                let reason = match outcome {
                    Ok(()) => "Reconnecting to PipeWire…".to_owned(),
                    Err(err) => err,
                };
                let _ = events.unbounded_send(BackendEvent::Disconnected(reason));

                // Wait briefly before reconnecting, waking quickly if terminated.
                for _ in 0..10 {
                    if thread_terminated.load(Ordering::SeqCst) || events.is_closed() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
        })
        .expect("spawn pipewire backend thread");

    CommandSender::new(move |command| {
        if matches!(command, Command::Terminate) {
            terminated.store(true, Ordering::SeqCst);
        }
        if let Ok(guard) = active_tx.lock()
            && let Some(tx) = guard.as_ref()
        {
            let _ = tx.send(command);
        }
    })
}

/// One PipeWire connection session: build the loop, wire up listeners, run
/// until disconnected, asked to reconnect, or terminated.
fn run_once(
    events: &EventSender,
    cmd_rx: pw::channel::Receiver<Command>,
    terminated: &Arc<AtomicBool>,
) -> Result<(), String> {
    let main_loop = pw::main_loop::MainLoopRc::new(None).map_err(|e| format!("main loop: {e}"))?;
    let context =
        pw::context::ContextRc::new(&main_loop, None).map_err(|e| format!("context: {e}"))?;
    let core = context
        .connect_rc(None)
        .map_err(|e| format!("connect to PipeWire: {e}"))?;
    let registry = core
        .get_registry_rc()
        .map_err(|e| format!("get registry: {e}"))?;

    let _ = events.unbounded_send(BackendEvent::Connected { is_mock: false });

    let shared = Rc::new(RefCell::new(Shared {
        devices: BTreeMap::new(),
        settings: BTreeMap::new(),
        metadata: None,
        metadata_listener: None,
        metadata_id: None,
        events: events.clone(),
    }));

    let disconnect_reason: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    // Report core-level errors to the GUI; quit the loop on core disconnect so
    // the outer loop automatically reconnects.
    let _core_listener = {
        let events = events.clone();
        let ml_weak = main_loop.downgrade();
        let disconnect_reason = disconnect_reason.clone();
        core.add_listener_local()
            .error(move |id, _seq, res, message| {
                if res == -32 || res == -104 || res == -108 {
                    *disconnect_reason.borrow_mut() =
                        Some(format!("PipeWire disconnected: {message}"));
                    if let Some(ml) = ml_weak.upgrade() {
                        ml.quit();
                    }
                } else {
                    let _ = events.unbounded_send(BackendEvent::Error(format!(
                        "PipeWire error on object {id} ({res}): {message}"
                    )));
                }
            })
            .register()
    };

    let registry_weak = registry.downgrade();
    let _registry_listener = {
        let shared = shared.clone();
        let ml_weak = main_loop.downgrade();
        let ml_weak_remove = main_loop.downgrade();
        let shared_remove = shared.clone();
        registry
            .add_listener_local()
            .global(move |obj| {
                let Some(registry) = registry_weak.upgrade() else {
                    return;
                };
                handle_global(&registry, &shared, obj);
                emit_or_quit(&shared, &ml_weak);
            })
            .global_remove(move |id| {
                let mut state = shared_remove.borrow_mut();
                let mut changed = state.devices.remove(&id).is_some();
                if state.metadata_id == Some(id) {
                    state.metadata = None;
                    state.metadata_listener = None;
                    state.metadata_id = None;
                    changed = true;
                }
                drop(state);
                if changed {
                    emit_or_quit(&shared_remove, &ml_weak_remove);
                }
            })
            .register()
    };

    // Attach the command receiver so sends wake the loop.
    let _attached = {
        let main_loop_weak = main_loop.downgrade();
        let shared = shared.clone();
        let terminated = terminated.clone();
        cmd_rx.attach(main_loop.loop_(), move |command| match command {
            Command::Terminate => {
                terminated.store(true, Ordering::SeqCst);
                if let Some(ml) = main_loop_weak.upgrade() {
                    ml.quit();
                }
            }
            Command::Reconnect => {
                if let Some(ml) = main_loop_weak.upgrade() {
                    ml.quit();
                }
            }
            Command::Refresh => emit_or_quit(&shared, &main_loop_weak),
            Command::SetSettings(pairs) => {
                let state = shared.borrow();
                if let Some(metadata) = &state.metadata {
                    for (key, value) in pairs {
                        metadata.set_property(SETTINGS_SUBJECT, &key, None, value.as_deref());
                    }
                } else {
                    let _ = state.events.unbounded_send(BackendEvent::Error(
                        "PipeWire settings metadata is not available yet".to_owned(),
                    ));
                }
            }
        })
    };

    main_loop.run();

    if let Some(reason) = disconnect_reason.borrow_mut().take() {
        Err(reason)
    } else {
        Ok(())
    }
}

/// React to a newly-announced global object: track audio nodes, and bind the
/// `settings` metadata the first time we see it.
fn handle_global(
    registry: &pw::registry::RegistryRc,
    shared: &Rc<RefCell<Shared>>,
    obj: &pw::registry::GlobalObject<&spa::utils::dict::DictRef>,
) {
    let Some(props) = obj.props else {
        return;
    };

    match obj.type_ {
        ObjectType::Node => {
            if let Some(device) = device_from_props(obj.id, props) {
                shared.borrow_mut().devices.insert(obj.id, device);
            }
        }
        ObjectType::Metadata => {
            if props.get("metadata.name") != Some(SETTINGS_METADATA_NAME) {
                return;
            }
            // Already bound (e.g. a duplicate announce)? Leave it.
            if shared.borrow().metadata.is_some() {
                return;
            }
            let Ok(metadata) = registry.bind::<Metadata, _>(obj) else {
                return;
            };
            // Binding replays every existing property to this listener, so the
            // settings map fills in immediately after registration.
            let listener = metadata
                .add_listener_local()
                .property({
                    let shared = shared.clone();
                    move |subject, key, _type, value| {
                        if subject != SETTINGS_SUBJECT {
                            return 0;
                        }
                        let mut state = shared.borrow_mut();
                        match (key, value) {
                            (Some(key), Some(value)) => {
                                state.settings.insert(key.to_owned(), value.to_owned());
                            }
                            (Some(key), None) => {
                                state.settings.remove(key);
                            }
                            (None, _) => state.settings.clear(),
                        }
                        drop(state);
                        let _ = shared.borrow().emit();
                        0
                    }
                })
                .register();

            let mut state = shared.borrow_mut();
            state.metadata = Some(metadata);
            state.metadata_listener = Some(listener);
            state.metadata_id = Some(obj.id);
        }
        _ => {}
    }
}
