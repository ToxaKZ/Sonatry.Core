mod error;
mod graph;
mod profile;
mod request;
mod transcript_segment;

pub use error::{CoreError, CoreResult};
pub use graph::{PipelineConnection, PipelineDefinition, PipelineNode, PipelineOutput};
pub use profile::SessionProfile;
pub use request::{SessionRequest, TrackInput};
pub use transcript_segment::TranscriptSegment;

/// Largest exact JSON microsecond timestamp shared by Rust, .NET and JavaScript.
pub const MAX_TIME_US: u64 = 9_007_199_254_740_991;

/// Largest revision/version shared with the .NET application contracts.
pub const MAX_REVISION: u32 = 2_147_483_647;
