use crate::{capture_plan::CapturePlan, consumer::CaptureConsumer};
use sonatry_core::{AudioFrame, CoreError, CoreResult};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

pub(crate) struct CaptureSession {
    pub plan: CapturePlan,
    pub cancellation: CancellationToken,
    pub completion: watch::Receiver<Option<CoreResult<()>>>,
    pub receivers: Mutex<HashMap<String, mpsc::Receiver<AudioFrame>>>,
}

impl CaptureSession {
    pub fn subscribe(self: &Arc<Self>, track: &str) -> CoreResult<CaptureConsumer> {
        let receiver = self
            .receivers
            .lock()
            .map_err(|_| {
                CoreError::new(
                    "capture_failed",
                    "The capture track registry is unavailable.",
                )
            })?
            .remove(track)
            .ok_or_else(|| {
                CoreError::new(
                    "invalid_capture_track",
                    "A native track can have only one source consumer.",
                )
            })?;
        Ok(CaptureConsumer {
            session: self.clone(),
            receiver,
        })
    }

    pub async fn wait_finished(&self) -> CoreResult<()> {
        let mut completed = self.completion.clone();
        let waiting = async {
            while completed.borrow_and_update().is_none() {
                completed.changed().await.map_err(|_| {
                    CoreError::new(
                        "capture_worker_failed",
                        "The native capture worker ended without a result.",
                    )
                })?;
            }
            Ok(())
        };
        tokio::time::timeout(std::time::Duration::from_secs(15), waiting)
            .await
            .map_err(|_| {
                CoreError::new(
                    "capture_cleanup_failed",
                    "The native capture worker did not finish cleanup.",
                )
            })?
    }
}
