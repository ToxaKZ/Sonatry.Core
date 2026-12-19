use crate::PluginInstance;
use sonatry_types::TrackInput;

/// A selected session track and the configured source instance that produces it.
#[derive(Clone, Debug)]
pub struct SessionSource {
    pub track: TrackInput,
    pub instance: PluginInstance,
}
