use crate::CaptureManager;
use async_trait::async_trait;
use sonatry_core::{CoreError, CoreResult, Module, ModuleContext, Payload};
use std::sync::Arc;

pub(crate) struct MacOsSource {
    pub manager: Arc<CaptureManager>,
}

#[async_trait]
impl Module for MacOsSource {
    async fn run(self: Box<Self>, context: ModuleContext) -> CoreResult<()> {
        let mut consumer = self.manager.subscribe(&context)?;
        let result = read(&mut consumer, &context).await;
        if result.is_err() {
            consumer.session.cancellation.cancel();
            consumer.session.wait_finished().await?;
        }
        result
    }
}

async fn read(
    consumer: &mut crate::consumer::CaptureConsumer,
    context: &ModuleContext,
) -> CoreResult<()> {
    loop {
        let frame = tokio::select! {
            biased;
            _=context.cancellation.cancelled()=>return Err(CoreError::canceled()),
            frame=consumer.receiver.recv()=>frame,
        };
        match frame {
            Some(frame) => context.send("audio.frame", Payload::Audio(frame)).await?,
            None => {
                return consumer
                    .session
                    .completion
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| {
                        Err(CoreError::new(
                            "capture_worker_failed",
                            "The native capture worker ended without a result.",
                        ))
                    });
            }
        }
    }
}
