use crate::CaptureKind;

#[derive(Clone, Debug)]
pub(crate) struct CaptureTrack {
    pub id: String,
    pub kind: CaptureKind,
    pub device: String,
    pub queue_capacity: usize,
}
