use crate::{Payload, SessionSource};
use sonatry_types::{CoreError, CoreResult, SessionProfile, TrackInput};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, Semaphore, mpsc},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub struct ModuleContext {
    pub session_id: Uuid,
    pub profile: SessionProfile,
    pub track: TrackInput,
    pub session_sources: Arc<Vec<SessionSource>>,
    pub cancellation: CancellationToken,
    pub stop: CancellationToken,
    pub compute: Arc<Semaphore>,
    pub external_input: Option<mpsc::Receiver<Payload>>,
    pub(crate) inputs: HashMap<String, mpsc::Receiver<Payload>>,
    pub(crate) outputs: HashMap<String, Vec<mpsc::Sender<Payload>>>,
    pub(crate) output_schemas: HashMap<String, String>,
    pub(crate) audio_drained: Arc<Notify>,
    pub(crate) sink: crate::output_sink::OutputSink,
}

impl ModuleContext {
    pub async fn receive(&mut self, port: &str) -> CoreResult<Option<Payload>> {
        let receiver = self.inputs.get_mut(port).ok_or_else(|| {
            CoreError::new("invalid_port", format!("Input '{port}' is not declared."))
        })?;
        tokio::select! {
            _ = self.cancellation.cancelled() => Err(CoreError::canceled()),
            value = receiver.recv() => Ok(value),
        }
    }

    pub async fn send(&self, port: &str, payload: Payload) -> CoreResult<()> {
        self.cancellation_check()?;
        let schema = self.output_schemas.get(port).ok_or_else(|| {
            CoreError::new("invalid_port", format!("Output '{port}' is not declared."))
        })?;
        if schema != payload.schema() {
            return Err(CoreError::new(
                "invalid_payload",
                "The emitted payload does not match its declared port schema.",
            ));
        }
        payload.validate()?;
        let wrong_owner = match &payload {
            Payload::Speech(segment) => segment.track_id != self.track.id,
            Payload::Transcript(segment) => {
                segment.session_id != self.session_id || segment.track_id != self.track.id
            }
            _ => false,
        };
        if wrong_owner {
            return Err(CoreError::new(
                "invalid_payload",
                "A module output must belong to its own session and track.",
            ));
        }
        // Keep the frame while a slow reader drains the bounded PCM output.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let drained = self.audio_drained.notified();
            match (self.sink)(port, &payload) {
                Ok(()) => break,
                Err(error) if error.code == "audio_output_overrun" => {
                    tokio::select! {
                        biased;
                        _ = self.cancellation.cancelled() => return Err(CoreError::canceled()),
                        _ = tokio::time::sleep_until(deadline) => return Err(error),
                        _ = drained => {}
                    }
                }
                Err(error) => return Err(error),
            }
        }
        if let Some(senders) = self.outputs.get(port) {
            for sender in senders {
                tokio::select! {
                    _ = self.cancellation.cancelled() => return Err(CoreError::canceled()),
                    result = sender.send(payload.clone()) => result.map_err(|_| CoreError::new("pipeline_closed", "A downstream processing module closed its input."))?,
                }
            }
        }
        Ok(())
    }

    pub fn cancellation_check(&self) -> CoreResult<()> {
        if self.cancellation.is_cancelled() {
            Err(CoreError::canceled())
        } else {
            Ok(())
        }
    }
}
