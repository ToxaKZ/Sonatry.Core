//! macOS CoreAudio sources sharing one native helper and monotonic clock per session.

mod capture_kind;
mod capture_plan;
mod capture_session;
mod capture_track;
mod command;
mod consumer;
mod device;
mod discovery;
mod factory;
mod frame_counter;
mod manager;
mod message;
mod permission;
mod protocol;
mod pump;
mod source;

pub use capture_kind::CaptureKind;
pub use command::{discover_devices, request_permission};
pub use device::CaptureDevice;
pub use discovery::CaptureDiscovery;
pub use factory::MacOsCaptureFactory;
pub use manager::CaptureManager;
pub use permission::CapturePermission;
