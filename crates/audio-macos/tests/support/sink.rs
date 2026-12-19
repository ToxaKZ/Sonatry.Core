use async_trait::async_trait;
use sonatry_core::*;

pub struct Sink {
    pub delay: u64,
}

#[async_trait]
impl Module for Sink {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        while let Some(frame) = context.receive("audio.frame").await? {
            let Payload::Audio(frame) = frame else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Fixture sink expects audio",
                ));
            };
            if self.delay > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(self.delay)).await;
            }
            context.send("observed",Payload::Json(serde_json::json!({"trackId":context.track.id,"startSample":frame.start_sample,"sampleCount":frame.samples.len(),"lastSample":frame.samples.last()}))).await?;
        }
        Ok(())
    }
}
