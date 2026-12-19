use crate::capture_session::CaptureSession;
use sonatry_core::AudioFrame;
use std::sync::Arc;
use tokio::sync::mpsc;

pub(crate) struct CaptureConsumer {
    pub session: Arc<CaptureSession>,
    pub receiver: mpsc::Receiver<AudioFrame>,
}

impl Drop for CaptureConsumer {
    fn drop(&mut self) {
        if self.session.completion.borrow().is_none() {
            self.session.cancellation.cancel();
        }
    }
}
