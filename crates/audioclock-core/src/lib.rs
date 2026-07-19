//! Audioclock core: the pure, side-effect-free heart of the application.
//!
//! This crate holds the domain model, its validation, generation of the
//! PipeWire/WirePlumber config fragments, foreign-config conflict detection,
//! and load/save of the persisted state. It deliberately depends on neither
//! PipeWire nor the GUI so its logic can be exhaustively unit-tested.

pub mod conflict;
pub mod fragment;
pub mod model;
pub mod store;
pub mod validate;

pub use model::{
    AppState, COMMON_QUANTA, COMMON_RATES, ClockSettings, DeviceMatch, DeviceRule,
    ResampleSettings, SampleFormat,
};
pub use validate::{ValidationError, ValidationWarning, validate_app_state};
