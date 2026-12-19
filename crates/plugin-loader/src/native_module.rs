use std::{ffi::CString, sync::Arc};

use async_trait::async_trait;
use sonatry_core::{CoreError, CoreResult, Module, ModuleContext, Payload};

use crate::{native_instance::NativeInstance, native_plugin::NativePlugin};

pub(crate) struct NativeModule {
    pub plugin: Arc<NativePlugin>,
    pub settings: CString,
}

#[async_trait]
impl Module for NativeModule {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        let input = self.plugin.definition.consumes[0].name.clone();
        let output = self.plugin.definition.produces[0].name.clone();
        let Self { plugin, settings } = *self;
        let mut instance =
            tokio::task::spawn_blocking(move || NativeInstance::create(plugin, settings))
                .await
                .map_err(|_| {
                    CoreError::new(
                        "plugin_worker_failed",
                        "Native processor initialization failed.",
                    )
                })??;
        context.cancellation_check()?;
        while let Some(payload) = context.receive(&input).await? {
            let Payload::Audio(frame) = payload else {
                return Err(CoreError::new(
                    "invalid_audio",
                    "Native audio processor received a different payload.",
                ));
            };
            let (returned, result) = tokio::task::spawn_blocking(move || {
                let result = instance.process(frame);
                (instance, result)
            })
            .await
            .map_err(|_| {
                CoreError::new(
                    "plugin_worker_failed",
                    "Native audio processor worker failed.",
                )
            })?;
            instance = returned;
            context.cancellation_check()?;
            context.send(&output, Payload::Audio(result?)).await?;
        }
        Ok(())
    }
}
