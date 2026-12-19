use crate::{
    capture_plan::CapturePlan, capture_session::CaptureSession, consumer::CaptureConsumer, pump,
};
use sonatry_core::{CoreError, CoreResult, ModuleContext};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

/// Shares one helper across native tracks in a session, with independent sessions.
#[derive(Default)]
pub struct CaptureManager {
    sessions: Mutex<HashMap<Uuid, Weak<CaptureSession>>>,
}

impl CaptureManager {
    pub(crate) fn subscribe(&self, context: &ModuleContext) -> CoreResult<CaptureConsumer> {
        let plan = CapturePlan::from_context(context)?;
        let mut sessions = self.sessions.lock().map_err(|_| {
            CoreError::new(
                "capture_failed",
                "The capture session registry is unavailable.",
            )
        })?;
        sessions.retain(|_, session| session.strong_count() > 0);
        let session = match sessions.get(&context.session_id).and_then(Weak::upgrade) {
            Some(session) => session,
            None => {
                let mut senders = HashMap::new();
                let mut receivers = HashMap::new();
                for track in &plan.tracks {
                    let (sender, receiver) = mpsc::channel(track.queue_capacity);
                    senders.insert(track.id.clone(), sender);
                    receivers.insert(track.id.clone(), receiver);
                }
                let (completion, completed) = watch::channel(None);
                let session = Arc::new(CaptureSession {
                    plan,
                    cancellation: context.cancellation.child_token(),
                    completion: completed,
                    receivers: Mutex::new(receivers),
                });
                let worker = session.clone();
                let stop = context.stop.clone();
                tokio::spawn(async move {
                    let result =
                        pump::capture(&worker.plan, &senders, &worker.cancellation, &stop).await;
                    completion.send_replace(Some(result));
                    drop(senders);
                });
                sessions.insert(context.session_id, Arc::downgrade(&session));
                session
            }
        };
        session.subscribe(&context.track.id)
    }
}

impl Drop for CaptureManager {
    fn drop(&mut self) {
        let sessions = self
            .sessions
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for session in sessions.values().filter_map(Weak::upgrade) {
            session.cancellation.cancel();
        }
    }
}
