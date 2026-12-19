use crate::{CaptureDevice, CapturePermission};
use serde::{Deserialize, Serialize};

/// Device enumeration and permission status returned by the native helper.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureDiscovery {
    pub devices: Vec<CaptureDevice>,
    pub permission: CapturePermission,
}
