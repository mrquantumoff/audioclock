//! PipeWire-facing runtime models and backend interface.

use audioclock_core::{AudioFormat, DeviceId, SampleFormat};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BackendError {
    #[error("PipeWire is disconnected")]
    Disconnected,
    #[error("operation is unsupported by this backend")]
    Unsupported,
    #[error("invalid runtime rate {0}")]
    InvalidRate(u32),
    #[error("i/o error at {path}: {source}")]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, BackendError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSnapshot {
    pub connection: ConnectionState,
    pub graph: GraphClockState,
    pub devices: Vec<DeviceInfo>,
    pub streams: Vec<StreamInfo>,
    pub clients: Vec<ClientInfo>,
    pub warnings: Vec<String>,
}

impl AudioSnapshot {
    pub fn disconnected() -> Self {
        Self {
            connection: ConnectionState::Disconnected,
            graph: GraphClockState::default(),
            devices: Vec::new(),
            streams: Vec::new(),
            clients: Vec::new(),
            warnings: vec!["PipeWire session is not connected".to_owned()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Connecting,
    Disconnected,
    Reconnecting,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphClockState {
    pub active_rate: Option<u32>,
    pub default_rate: Option<u32>,
    pub allowed_rates: Vec<u32>,
    pub force_rate: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub display_name: String,
    pub media_class: Option<String>,
    pub direction: Direction,
    pub active_format: NodeFormatInfo,
    pub hardware_format: HardwareFormatInfo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    pub node_id: u32,
    pub node_name: String,
    pub application_name: Option<String>,
    pub binary: Option<String>,
    pub pid: Option<u32>,
    pub media_class: Option<String>,
    pub direction: Direction,
    pub target: Option<DeviceId>,
    pub format: NodeFormatInfo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    pub id: u32,
    pub name: Option<String>,
    pub binary: Option<String>,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeFormatInfo {
    Known(AudioFormat),
    Idle,
    Unknown,
    Unsupported(String),
    PermissionDenied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HardwareFormatInfo {
    Confirmed(AudioFormat),
    Idle,
    Unavailable(String),
    PermissionDenied,
}

pub trait AudioBackend {
    fn snapshot(&self) -> AudioSnapshot;
    fn set_force_rate(&self, rate: Option<u32>) -> Result<()>;
    fn set_allowed_rates_runtime(&self, rates: &[u32]) -> Result<()>;
    fn refresh_params(&self, node_id: u32) -> Result<NodeFormatInfo>;
}

pub type ObjectProperties = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryObjectKind {
    Client,
    Device,
    Node,
    Link,
    Metadata,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryObject {
    pub id: u32,
    pub kind: RegistryObjectKind,
    pub properties: ObjectProperties,
}

impl RegistryObject {
    pub fn new(id: u32, kind: RegistryObjectKind, properties: ObjectProperties) -> Self {
        Self {
            id,
            kind,
            properties,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeWireSettingsMetadata {
    pub clock_rate: Option<u32>,
    pub default_clock_rate: Option<u32>,
    pub allowed_rates: Vec<u32>,
    pub force_rate: Option<u32>,
}

impl PipeWireSettingsMetadata {
    pub fn from_properties(properties: &ObjectProperties) -> Self {
        let force_rate = property(properties, "clock.force-rate")
            .and_then(parse_u32)
            .filter(|rate| *rate != 0);
        Self {
            clock_rate: property(properties, "clock.rate").and_then(parse_u32),
            default_clock_rate: property(properties, "default.clock.rate").and_then(parse_u32),
            allowed_rates: property(properties, "clock.allowed-rates")
                .or_else(|| property(properties, "default.clock.allowed-rates"))
                .map_or_else(Vec::new, parse_rate_list),
            force_rate,
        }
    }

    pub fn graph_clock_state(&self) -> GraphClockState {
        GraphClockState {
            active_rate: self.clock_rate.or(self.default_clock_rate),
            default_rate: self.default_clock_rate,
            allowed_rates: self.allowed_rates.clone(),
            force_rate: self.force_rate,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataWrite {
    pub key: &'static str,
    pub value: String,
}

pub fn force_rate_metadata_write(rate: Option<u32>) -> Result<MetadataWrite> {
    if let Some(rate) = rate {
        validate_runtime_rate(rate)?;
    }
    Ok(MetadataWrite {
        key: "clock.force-rate",
        value: rate.map_or_else(|| "0".to_owned(), |rate| rate.to_string()),
    })
}

pub fn allowed_rates_metadata_write(rates: &[u32]) -> Result<MetadataWrite> {
    for rate in rates {
        validate_runtime_rate(*rate)?;
    }
    Ok(MetadataWrite {
        key: "clock.allowed-rates",
        value: format!(
            "[ {} ]",
            rates
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        ),
    })
}

pub fn snapshot_from_registry_objects(objects: &[RegistryObject]) -> AudioSnapshot {
    let clients = objects
        .iter()
        .filter(|object| object.kind == RegistryObjectKind::Client)
        .map(client_from_object)
        .collect::<Vec<_>>();

    let node_stable_keys = objects
        .iter()
        .filter(|object| object.kind == RegistryObjectKind::Node)
        .filter_map(|object| stable_node_key(object).map(|key| (object.id, key)))
        .collect::<BTreeMap<_, _>>();

    let devices = objects
        .iter()
        .filter(|object| object.kind == RegistryObjectKind::Node)
        .filter(|object| is_device_node(&object.properties))
        .map(device_from_node)
        .collect::<Vec<_>>();

    let streams = objects
        .iter()
        .filter(|object| object.kind == RegistryObjectKind::Node)
        .filter(|object| is_stream_node(&object.properties))
        .map(|object| stream_from_node(object, &node_stable_keys))
        .collect::<Vec<_>>();

    let graph = objects
        .iter()
        .find(|object| object.kind == RegistryObjectKind::Metadata)
        .map(|object| PipeWireSettingsMetadata::from_properties(&object.properties))
        .map_or_else(GraphClockState::default, |metadata| {
            metadata.graph_clock_state()
        });

    AudioSnapshot {
        connection: ConnectionState::Connected,
        graph,
        devices,
        streams,
        clients,
        warnings: Vec::new(),
    }
}

#[derive(Debug, Default)]
pub struct RegistryTracker {
    objects: BTreeMap<u32, RegistryObject>,
    metadata_properties: ObjectProperties,
}

impl RegistryTracker {
    pub fn upsert(&mut self, object: RegistryObject) {
        self.objects.insert(object.id, object);
    }

    pub fn remove(&mut self, id: u32) {
        self.objects.remove(&id);
    }

    pub fn set_metadata_property(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.metadata_properties.insert(key.into(), value.into());
    }

    pub fn clear_metadata_property(&mut self, key: &str) {
        self.metadata_properties.remove(key);
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        let mut objects = self.objects.values().cloned().collect::<Vec<_>>();
        if !self.metadata_properties.is_empty() {
            objects.push(RegistryObject::new(
                u32::MAX,
                RegistryObjectKind::Metadata,
                self.metadata_properties.clone(),
            ));
        }

        let mut snapshot = snapshot_from_registry_objects(&objects);
        snapshot.connection = ConnectionState::Connected;
        snapshot
    }
}

pub fn is_settings_metadata(properties: &ObjectProperties) -> bool {
    property(properties, "metadata.name").or_else(|| property(properties, "pipewire.metadata.name"))
        == Some("settings")
}

#[derive(Debug, Default)]
pub struct DisconnectedBackend;

impl AudioBackend for DisconnectedBackend {
    fn snapshot(&self) -> AudioSnapshot {
        AudioSnapshot::disconnected()
    }

    fn set_force_rate(&self, _rate: Option<u32>) -> Result<()> {
        Err(BackendError::Disconnected)
    }

    fn set_allowed_rates_runtime(&self, _rates: &[u32]) -> Result<()> {
        Err(BackendError::Disconnected)
    }

    fn refresh_params(&self, _node_id: u32) -> Result<NodeFormatInfo> {
        Err(BackendError::Disconnected)
    }
}

#[derive(Debug)]
pub struct MemoryBackend {
    snapshot: Mutex<AudioSnapshot>,
}

impl MemoryBackend {
    pub fn new(snapshot: AudioSnapshot) -> Self {
        Self {
            snapshot: Mutex::new(snapshot),
        }
    }
}

impl AudioBackend for MemoryBackend {
    fn snapshot(&self) -> AudioSnapshot {
        self.snapshot.lock().map_or_else(
            |_| AudioSnapshot::disconnected(),
            |snapshot| snapshot.clone(),
        )
    }

    fn set_force_rate(&self, rate: Option<u32>) -> Result<()> {
        if let Some(rate) = rate {
            validate_runtime_rate(rate)?;
        }
        let mut snapshot = self
            .snapshot
            .lock()
            .map_err(|_| BackendError::Other("backend snapshot lock poisoned".to_owned()))?;
        snapshot.graph.force_rate = rate;
        if let Some(rate) = rate {
            snapshot.graph.active_rate = Some(rate);
        }
        Ok(())
    }

    fn set_allowed_rates_runtime(&self, rates: &[u32]) -> Result<()> {
        for rate in rates {
            validate_runtime_rate(*rate)?;
        }
        let mut snapshot = self
            .snapshot
            .lock()
            .map_err(|_| BackendError::Other("backend snapshot lock poisoned".to_owned()))?;
        snapshot.graph.allowed_rates = rates.to_vec();
        Ok(())
    }

    fn refresh_params(&self, node_id: u32) -> Result<NodeFormatInfo> {
        let snapshot = self
            .snapshot
            .lock()
            .map_err(|_| BackendError::Other("backend snapshot lock poisoned".to_owned()))?;

        if let Some(stream) = snapshot
            .streams
            .iter()
            .find(|stream| stream.node_id == node_id)
        {
            return Ok(stream.format.clone());
        }
        if let Some(device) = snapshot
            .devices
            .iter()
            .find(|device| device.id.pipewire_id == Some(node_id))
        {
            return Ok(device.active_format.clone());
        }

        Err(BackendError::Other(format!("node {node_id} was not found")))
    }
}

pub fn validate_runtime_rate(rate: u32) -> Result<()> {
    if rate == 0 {
        return Err(BackendError::InvalidRate(rate));
    }
    Ok(())
}

fn client_from_object(object: &RegistryObject) -> ClientInfo {
    ClientInfo {
        id: object.id,
        name: property(&object.properties, "application.name")
            .or_else(|| property(&object.properties, "pipewire.client.name"))
            .map(ToOwned::to_owned),
        binary: property(&object.properties, "application.process.binary").map(ToOwned::to_owned),
        pid: property(&object.properties, "application.process.id").and_then(parse_u32),
    }
}

fn device_from_node(object: &RegistryObject) -> DeviceInfo {
    let stable_key = stable_node_key(object).unwrap_or_else(|| format!("node-{}", object.id));
    DeviceInfo {
        id: DeviceId {
            stable_key,
            pipewire_id: Some(object.id),
        },
        display_name: property(&object.properties, "node.description")
            .or_else(|| property(&object.properties, "device.description"))
            .or_else(|| property(&object.properties, "node.nick"))
            .or_else(|| property(&object.properties, "node.name"))
            .unwrap_or("Unknown device")
            .to_owned(),
        media_class: property(&object.properties, "media.class").map(ToOwned::to_owned),
        direction: direction_from_media_class(property(&object.properties, "media.class")),
        active_format: node_format_from_properties(&object.properties),
        hardware_format: HardwareFormatInfo::Unavailable("not probed".to_owned()),
    }
}

fn stream_from_node(
    object: &RegistryObject,
    node_stable_keys: &BTreeMap<u32, String>,
) -> StreamInfo {
    StreamInfo {
        node_id: object.id,
        node_name: property(&object.properties, "node.name")
            .map_or_else(|| format!("node-{}", object.id), ToOwned::to_owned),
        application_name: property(&object.properties, "application.name").map(ToOwned::to_owned),
        binary: property(&object.properties, "application.process.binary").map(ToOwned::to_owned),
        pid: property(&object.properties, "application.process.id").and_then(parse_u32),
        media_class: property(&object.properties, "media.class").map(ToOwned::to_owned),
        direction: direction_from_media_class(property(&object.properties, "media.class")),
        target: stream_target(&object.properties, node_stable_keys),
        format: node_format_from_properties(&object.properties),
    }
}

fn stable_node_key(object: &RegistryObject) -> Option<String> {
    property(&object.properties, "node.name")
        .or_else(|| property(&object.properties, "device.name"))
        .map(ToOwned::to_owned)
}

fn stream_target(
    properties: &ObjectProperties,
    node_stable_keys: &BTreeMap<u32, String>,
) -> Option<DeviceId> {
    let raw =
        property(properties, "target.object").or_else(|| property(properties, "node.target"))?;
    if let Some(node_id) = parse_u32(raw)
        && let Some(stable_key) = node_stable_keys.get(&node_id)
    {
        return Some(DeviceId {
            stable_key: stable_key.clone(),
            pipewire_id: Some(node_id),
        });
    }
    Some(DeviceId {
        stable_key: raw.to_owned(),
        pipewire_id: parse_u32(raw),
    })
}

fn node_format_from_properties(properties: &ObjectProperties) -> NodeFormatInfo {
    let format = property(properties, "audio.format");
    let rate = property(properties, "audio.rate").and_then(parse_u32);
    let channels = property(properties, "audio.channels").and_then(parse_u32);

    match format {
        Some(format_str) if !format_str.is_empty() => {
            let sample_format = SampleFormat::from_alsa_hw_params(format_str);
            if matches!(sample_format, SampleFormat::Unknown(_)) {
                NodeFormatInfo::Unsupported(format!("unknown format: {format_str}"))
            } else {
                NodeFormatInfo::Known(AudioFormat {
                    sample_format,
                    rate,
                    channels,
                })
            }
        }
        _ => NodeFormatInfo::Unknown,
    }
}

fn is_device_node(properties: &ObjectProperties) -> bool {
    matches!(
        property(properties, "media.class"),
        Some("Audio/Sink" | "Audio/Source")
    )
}

fn is_stream_node(properties: &ObjectProperties) -> bool {
    property(properties, "media.class")
        .is_some_and(|media_class| media_class.starts_with("Stream/"))
}

fn direction_from_media_class(media_class: Option<&str>) -> Direction {
    match media_class {
        Some("Audio/Sink" | "Stream/Output/Audio") => Direction::Output,
        Some("Audio/Source" | "Stream/Input/Audio") => Direction::Input,
        _ => Direction::Unknown,
    }
}

fn property<'a>(properties: &'a ObjectProperties, key: &str) -> Option<&'a str> {
    properties.get(key).map(String::as_str)
}

fn parse_u32(value: &str) -> Option<u32> {
    value.trim().parse().ok()
}

fn parse_rate_list(value: &str) -> Vec<u32> {
    value
        .trim_matches(|character| matches!(character, '[' | ']'))
        .split(|character: char| character.is_ascii_whitespace() || character == ',')
        .filter_map(parse_u32)
        .collect()
}

pub fn parse_hw_params(input: &str) -> HardwareFormatInfo {
    if input.trim().is_empty() || input.contains("closed") {
        return HardwareFormatInfo::Idle;
    }

    let mut format = None;
    let mut rate = None;
    let mut channels = None;

    for line in input.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "format" => format = Some(SampleFormat::from_alsa_hw_params(value)),
            "rate" => {
                rate = value
                    .split_whitespace()
                    .next()
                    .and_then(|raw| raw.parse().ok());
            }
            "channels" => channels = value.parse().ok(),
            _ => {}
        }
    }

    let Some(sample_format) = format else {
        return HardwareFormatInfo::Unavailable("missing format in hw_params".to_owned());
    };

    HardwareFormatInfo::Confirmed(AudioFormat {
        sample_format,
        rate,
        channels,
    })
}

pub fn read_hw_params(path: &Path) -> Result<HardwareFormatInfo> {
    let contents = fs::read_to_string(path).map_err(|source| BackendError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(parse_hw_params(&contents))
}

#[cfg(feature = "real-pipewire")]
pub mod real {
    //! `PipeWire` connection integration.

    pub use pipewire;

    use crate::{
        AudioSnapshot, BackendError, ConnectionState, MetadataWrite, ObjectProperties,
        RegistryObject, RegistryObjectKind, RegistryTracker, is_settings_metadata,
    };
    use pipewire::core::PW_ID_CORE;
    use pipewire::metadata::Metadata;
    use pipewire::proxy::Listener;
    use pipewire::types::ObjectType;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    #[derive(Debug)]
    pub struct PipeWireBackend {
        state: Arc<Mutex<RealBackendState>>,
        command_tx: mpsc::Sender<BackendCommand>,
    }

    #[derive(Debug)]
    struct RealBackendState {
        connection: ConnectionState,
        tracker: RegistryTracker,
        warnings: Vec<String>,
    }

    #[derive(Debug)]
    enum BackendCommand {
        SetMetadata {
            write: MetadataWrite,
            response_tx: mpsc::Sender<std::result::Result<(), String>>,
        },
    }

    struct LoopObjects {
        settings_metadata: BTreeMap<u32, Metadata>,
        listeners: Vec<Box<dyn Listener>>,
    }

    impl PipeWireBackend {
        pub fn connect() -> Result<Self, BackendError> {
            pipewire::init();
            let state = Arc::new(Mutex::new(RealBackendState {
                connection: ConnectionState::Connecting,
                tracker: RegistryTracker::default(),
                warnings: Vec::new(),
            }));

            let (ready_tx, ready_rx) = mpsc::channel();
            let (command_tx, command_rx) = mpsc::channel();
            spawn_registry_thread(state.clone(), ready_tx, command_rx);

            match ready_rx.recv_timeout(Duration::from_secs(2)) {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if let Ok(mut state) = state.lock() {
                        state.connection = ConnectionState::Disconnected;
                        state
                            .warnings
                            .push(format!("PipeWire connection failed: {error}"));
                    }
                }
                Err(error) => {
                    if let Ok(mut state) = state.lock() {
                        state.connection = ConnectionState::Reconnecting;
                        state
                            .warnings
                            .push(format!("PipeWire connection did not finish setup: {error}"));
                    }
                }
            }

            Ok(Self { state, command_tx })
        }
    }

    impl crate::AudioBackend for PipeWireBackend {
        fn snapshot(&self) -> AudioSnapshot {
            self.state.lock().map_or_else(
                |_| AudioSnapshot::disconnected(),
                |state| {
                    let mut snapshot = match state.connection {
                        ConnectionState::Connected => state.tracker.snapshot(),
                        ConnectionState::Connecting => AudioSnapshot {
                            connection: ConnectionState::Connecting,
                            graph: crate::GraphClockState::default(),
                            devices: Vec::new(),
                            streams: Vec::new(),
                            clients: Vec::new(),
                            warnings: Vec::new(),
                        },
                        ConnectionState::Disconnected | ConnectionState::Reconnecting => {
                            AudioSnapshot::disconnected()
                        }
                    };
                    snapshot.connection = state.connection.clone();
                    snapshot.warnings.extend(state.warnings.clone());
                    snapshot
                },
            )
        }

        fn set_force_rate(&self, rate: Option<u32>) -> crate::Result<()> {
            send_metadata_command(&self.command_tx, crate::force_rate_metadata_write(rate)?)
        }

        fn set_allowed_rates_runtime(&self, rates: &[u32]) -> crate::Result<()> {
            send_metadata_command(
                &self.command_tx,
                crate::allowed_rates_metadata_write(rates)?,
            )
        }

        fn refresh_params(&self, _node_id: u32) -> crate::Result<crate::NodeFormatInfo> {
            Err(BackendError::Unsupported)
        }
    }

    fn spawn_registry_thread(
        state: Arc<Mutex<RealBackendState>>,
        ready_tx: mpsc::Sender<std::result::Result<(), String>>,
        command_rx: mpsc::Receiver<BackendCommand>,
    ) {
        thread::spawn(move || {
            if let Err(error) = run_registry_loop(&state, &ready_tx, command_rx) {
                let _ = ready_tx.send(Err(error.clone()));
                if let Ok(mut state) = state.lock() {
                    state.connection = ConnectionState::Disconnected;
                    state
                        .warnings
                        .push(format!("PipeWire registry loop exited: {error}"));
                }
            }
        });
    }

    fn run_registry_loop(
        state: &Arc<Mutex<RealBackendState>>,
        ready_tx: &mpsc::Sender<std::result::Result<(), String>>,
        command_rx: mpsc::Receiver<BackendCommand>,
    ) -> std::result::Result<(), String> {
        let main_loop =
            pipewire::main_loop::MainLoopRc::new(None).map_err(|error| error.to_string())?;
        let context = pipewire::context::ContextRc::new(&main_loop, None)
            .map_err(|error| error.to_string())?;
        let core = context
            .connect_rc(None)
            .map_err(|error| error.to_string())?;
        let registry = core.get_registry_rc().map_err(|error| error.to_string())?;
        let registry_weak = registry.downgrade();
        let loop_objects = Rc::new(RefCell::new(LoopObjects {
            settings_metadata: BTreeMap::new(),
            listeners: Vec::new(),
        }));

        let pending = core.sync(0).map_err(|error| error.to_string())?;
        let state_for_done = Arc::clone(state);
        let state_for_error = Arc::clone(state);
        let ready_for_done = mpsc::Sender::clone(ready_tx);
        let _core_listener = core
            .add_listener_local()
            .done(move |id, seq| {
                if id == PW_ID_CORE && seq == pending {
                    if let Ok(mut state) = state_for_done.lock() {
                        state.connection = ConnectionState::Connected;
                    }
                    let _ = ready_for_done.send(Ok(()));
                }
            })
            .error(move |id, seq, res, message| {
                if let Ok(mut state) = state_for_error.lock() {
                    state.connection = ConnectionState::Disconnected;
                    state.warnings.push(format!(
                        "PipeWire error id:{id} seq:{seq} res:{res}: {message}"
                    ));
                }
            })
            .register();

        let state_for_global = Arc::clone(state);
        let state_for_remove = Arc::clone(state);
        let objects_for_global = loop_objects.clone();
        let objects_for_remove = loop_objects.clone();
        let _registry_listener = registry
            .add_listener_local()
            .global(move |global| {
                let object = registry_object_from_global(global.id, &global.type_, global.props);
                if global.type_ == ObjectType::Metadata
                    && is_settings_metadata(&object.properties)
                    && let Some(registry) = registry_weak.upgrade()
                    && let Ok(metadata) = registry.bind::<Metadata, _>(global)
                {
                    let state_for_metadata = state_for_global.clone();
                    let listener = metadata
                        .add_listener_local()
                        .property(move |_subject, key, _type_, value| {
                            if let Some(key) = key
                                && let Ok(mut state) = state_for_metadata.lock()
                            {
                                if let Some(value) = value {
                                    state.tracker.set_metadata_property(key, value);
                                } else {
                                    state.tracker.clear_metadata_property(key);
                                }
                            }
                            0
                        })
                        .register();

                    let mut objects = objects_for_global.borrow_mut();
                    objects.settings_metadata.insert(global.id, metadata);
                    objects.listeners.push(Box::new(listener));
                }
                if let Ok(mut state) = state_for_global.lock() {
                    state.tracker.upsert(object);
                }
            })
            .global_remove(move |id| {
                if let Ok(mut state) = state_for_remove.lock() {
                    state.tracker.remove(id);
                }
                objects_for_remove
                    .borrow_mut()
                    .settings_metadata
                    .remove(&id);
            })
            .register();

        let objects_for_timer = loop_objects.clone();
        let state_for_timer = Arc::clone(state);
        let command_timer = main_loop.loop_().add_timer(move |_expirations| {
            while let Ok(command) = command_rx.try_recv() {
                handle_backend_command(&objects_for_timer, &state_for_timer, command);
            }
        });
        let _ = command_timer.update_timer(
            Some(Duration::from_millis(50)),
            Some(Duration::from_millis(50)),
        );

        main_loop.run();
        Ok(())
    }

    fn send_metadata_command(
        command_tx: &mpsc::Sender<BackendCommand>,
        write: MetadataWrite,
    ) -> crate::Result<()> {
        let (response_tx, response_rx) = mpsc::channel();
        command_tx
            .send(BackendCommand::SetMetadata { write, response_tx })
            .map_err(|error| {
                BackendError::Other(format!("PipeWire command queue closed: {error}"))
            })?;
        response_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|error| BackendError::Other(format!("PipeWire command timed out: {error}")))?
            .map_err(BackendError::Other)
    }

    fn handle_backend_command(
        loop_objects: &Rc<RefCell<LoopObjects>>,
        state: &Arc<Mutex<RealBackendState>>,
        command: BackendCommand,
    ) {
        match command {
            BackendCommand::SetMetadata { write, response_tx } => {
                let result = set_settings_metadata(loop_objects, state, &write);
                let _ = response_tx.send(result);
            }
        }
    }

    fn set_settings_metadata(
        loop_objects: &Rc<RefCell<LoopObjects>>,
        state: &Arc<Mutex<RealBackendState>>,
        write: &MetadataWrite,
    ) -> std::result::Result<(), String> {
        let objects = loop_objects.borrow();
        let Some(metadata) = objects.settings_metadata.values().next() else {
            return Err("PipeWire settings metadata is not available".to_owned());
        };

        metadata.set_property(0, write.key, None, Some(&write.value));
        if let Ok(mut state) = state.lock() {
            state
                .tracker
                .set_metadata_property(write.key, write.value.clone());
        }
        Ok(())
    }

    pub fn registry_kind_from_object_type(object_type: &ObjectType) -> RegistryObjectKind {
        match object_type {
            ObjectType::Client => RegistryObjectKind::Client,
            ObjectType::Device => RegistryObjectKind::Device,
            ObjectType::Node => RegistryObjectKind::Node,
            ObjectType::Link => RegistryObjectKind::Link,
            ObjectType::Metadata => RegistryObjectKind::Metadata,
            _ => RegistryObjectKind::Unknown,
        }
    }

    pub fn properties_from_dict(dict: &pipewire::spa::utils::dict::DictRef) -> ObjectProperties {
        dict.iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect()
    }

    pub fn registry_object_from_global(
        id: u32,
        object_type: &ObjectType,
        props: Option<&pipewire::spa::utils::dict::DictRef>,
    ) -> RegistryObject {
        RegistryObject::new(
            id,
            registry_kind_from_object_type(object_type),
            props.map_or_else(ObjectProperties::new, properties_from_dict),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn props(entries: &[(&str, &str)]) -> ObjectProperties {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn builds_snapshot_from_registry_objects() {
        let snapshot = snapshot_from_registry_objects(&[
            RegistryObject::new(
                10,
                RegistryObjectKind::Metadata,
                props(&[
                    ("clock.rate", "48000"),
                    ("default.clock.rate", "48000"),
                    ("clock.allowed-rates", "[ 44100 48000 96000 ]"),
                    ("clock.force-rate", "0"),
                ]),
            ),
            RegistryObject::new(
                20,
                RegistryObjectKind::Client,
                props(&[
                    ("application.name", "Firefox"),
                    ("application.process.binary", "firefox"),
                    ("application.process.id", "1234"),
                ]),
            ),
            RegistryObject::new(
                30,
                RegistryObjectKind::Node,
                props(&[
                    ("media.class", "Audio/Sink"),
                    ("node.name", "alsa_output.pci.test"),
                    ("node.description", "Test Speakers"),
                ]),
            ),
            RegistryObject::new(
                40,
                RegistryObjectKind::Node,
                props(&[
                    ("media.class", "Stream/Output/Audio"),
                    ("node.name", "firefox-output"),
                    ("application.name", "Firefox"),
                    ("application.process.binary", "firefox"),
                    ("application.process.id", "1234"),
                    ("target.object", "30"),
                ]),
            ),
        ]);

        assert_eq!(snapshot.connection, ConnectionState::Connected);
        assert_eq!(snapshot.graph.active_rate, Some(48_000));
        assert_eq!(snapshot.graph.allowed_rates, vec![44_100, 48_000, 96_000]);
        assert_eq!(snapshot.devices.len(), 1);
        assert_eq!(snapshot.devices[0].display_name, "Test Speakers");
        assert_eq!(snapshot.devices[0].direction, Direction::Output);
        assert_eq!(snapshot.streams.len(), 1);
        assert_eq!(
            snapshot.streams[0].application_name,
            Some("Firefox".to_owned())
        );
        assert_eq!(
            snapshot.streams[0].target,
            Some(DeviceId {
                stable_key: "alsa_output.pci.test".to_owned(),
                pipewire_id: Some(30),
            })
        );
        assert_eq!(snapshot.clients[0].pid, Some(1234));
    }

    #[test]
    fn registry_tracker_updates_removes_and_merges_metadata() {
        let mut tracker = RegistryTracker::default();
        tracker.upsert(RegistryObject::new(
            30,
            RegistryObjectKind::Node,
            props(&[
                ("media.class", "Audio/Sink"),
                ("node.name", "alsa_output.test"),
                ("node.description", "Test"),
            ]),
        ));
        tracker.set_metadata_property("clock.rate", "48000");
        tracker.set_metadata_property("clock.force-rate", "44100");

        let snapshot = tracker.snapshot();
        assert_eq!(snapshot.connection, ConnectionState::Connected);
        assert_eq!(snapshot.devices.len(), 1);
        assert_eq!(snapshot.graph.active_rate, Some(48_000));
        assert_eq!(snapshot.graph.force_rate, Some(44_100));

        tracker.clear_metadata_property("clock.force-rate");
        tracker.remove(30);
        let snapshot = tracker.snapshot();
        assert!(snapshot.devices.is_empty());
        assert_eq!(snapshot.graph.force_rate, None);
    }

    #[test]
    fn identifies_settings_metadata_objects() {
        assert!(is_settings_metadata(&props(&[(
            "metadata.name",
            "settings"
        )])));
        assert!(is_settings_metadata(&props(&[(
            "pipewire.metadata.name",
            "settings"
        )])));
        assert!(!is_settings_metadata(&props(&[(
            "metadata.name",
            "default"
        )])));
    }

    #[test]
    fn parses_settings_metadata_force_rate() {
        let metadata = PipeWireSettingsMetadata::from_properties(&props(&[
            ("clock.rate", "44100"),
            ("default.clock.rate", "48000"),
            ("clock.allowed-rates", "44100,48000"),
            ("clock.force-rate", "44100"),
        ]));

        assert_eq!(
            metadata.graph_clock_state(),
            GraphClockState {
                active_rate: Some(44_100),
                default_rate: Some(48_000),
                allowed_rates: vec![44_100, 48_000],
                force_rate: Some(44_100),
            }
        );
    }

    #[test]
    fn builds_runtime_metadata_writes() {
        assert_eq!(
            force_rate_metadata_write(Some(44_100)).expect("force write"),
            MetadataWrite {
                key: "clock.force-rate",
                value: "44100".to_owned(),
            }
        );
        assert_eq!(
            force_rate_metadata_write(None).expect("clear write"),
            MetadataWrite {
                key: "clock.force-rate",
                value: "0".to_owned(),
            }
        );
        assert_eq!(
            allowed_rates_metadata_write(&[44_100, 48_000]).expect("allowed write"),
            MetadataWrite {
                key: "clock.allowed-rates",
                value: "[ 44100 48000 ]".to_owned(),
            }
        );
    }

    #[test]
    fn memory_backend_applies_runtime_clock_changes() {
        let backend = MemoryBackend::new(AudioSnapshot {
            connection: ConnectionState::Connected,
            graph: GraphClockState {
                active_rate: Some(48_000),
                default_rate: Some(48_000),
                allowed_rates: vec![44_100, 48_000],
                force_rate: None,
            },
            devices: Vec::new(),
            streams: Vec::new(),
            clients: Vec::new(),
            warnings: Vec::new(),
        });

        backend.set_force_rate(Some(44_100)).expect("force rate");
        backend
            .set_allowed_rates_runtime(&[44_100, 48_000, 96_000])
            .expect("allowed rates");

        let snapshot = backend.snapshot();
        assert_eq!(snapshot.graph.active_rate, Some(44_100));
        assert_eq!(snapshot.graph.force_rate, Some(44_100));
        assert_eq!(snapshot.graph.allowed_rates, vec![44_100, 48_000, 96_000]);
    }

    #[test]
    fn memory_backend_rejects_invalid_runtime_rates() {
        let backend = MemoryBackend::new(AudioSnapshot::disconnected());

        assert!(matches!(
            backend.set_force_rate(Some(0)),
            Err(BackendError::InvalidRate(0))
        ));
        assert!(matches!(
            backend.set_allowed_rates_runtime(&[48_000, 0]),
            Err(BackendError::InvalidRate(0))
        ));
    }

    #[test]
    fn memory_backend_refreshes_known_node_format() {
        let format = NodeFormatInfo::Known(AudioFormat {
            sample_format: SampleFormat::F32LE,
            rate: Some(48_000),
            channels: Some(2),
        });
        let backend = MemoryBackend::new(AudioSnapshot {
            connection: ConnectionState::Connected,
            graph: GraphClockState::default(),
            devices: vec![DeviceInfo {
                id: DeviceId {
                    stable_key: "alsa_output.test".to_owned(),
                    pipewire_id: Some(30),
                },
                display_name: "Test".to_owned(),
                media_class: Some("Audio/Sink".to_owned()),
                direction: Direction::Output,
                active_format: format.clone(),
                hardware_format: HardwareFormatInfo::Idle,
            }],
            streams: Vec::new(),
            clients: Vec::new(),
            warnings: Vec::new(),
        });

        assert_eq!(backend.refresh_params(30).expect("format"), format);
    }

    #[test]
    fn parses_running_s16_hw_params() {
        let parsed = parse_hw_params(
            "access: MMAP_INTERLEAVED\nformat: S16_LE\nsubformat: STD\nchannels: 2\nrate: 48000 (48000/1)\n",
        );

        assert_eq!(
            parsed,
            HardwareFormatInfo::Confirmed(AudioFormat {
                sample_format: SampleFormat::S16LE,
                rate: Some(48_000),
                channels: Some(2),
            })
        );
    }

    #[test]
    fn parses_packed_24_bit_hw_params() {
        let parsed = parse_hw_params("format: S24_3LE\nchannels: 2\nrate: 96000 (96000/1)\n");

        assert_eq!(
            parsed,
            HardwareFormatInfo::Confirmed(AudioFormat {
                sample_format: SampleFormat::S24_3LE,
                rate: Some(96_000),
                channels: Some(2),
            })
        );
    }

    #[test]
    fn treats_closed_hw_params_as_idle() {
        assert_eq!(parse_hw_params("closed\n"), HardwareFormatInfo::Idle);
    }

    #[test]
    fn reports_malformed_hw_params() {
        assert_eq!(
            parse_hw_params("channels: 2\n"),
            HardwareFormatInfo::Unavailable("missing format in hw_params".to_owned())
        );
    }

    #[test]
    fn disconnected_backend_has_clear_state() {
        let snapshot = DisconnectedBackend.snapshot();

        assert_eq!(snapshot.connection, ConnectionState::Disconnected);
        assert_eq!(snapshot.warnings, vec!["PipeWire session is not connected"]);
    }
}
