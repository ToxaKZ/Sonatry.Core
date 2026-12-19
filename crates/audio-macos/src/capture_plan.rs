use crate::{CaptureKind, capture_track::CaptureTrack};
use sonatry_core::{CoreError, CoreResult, ModuleContext, PluginInstance};
use std::{collections::HashSet, path::PathBuf};

#[derive(Clone, Debug)]
pub(crate) struct CapturePlan {
    pub helper: PathBuf,
    pub tracks: Vec<CaptureTrack>,
}

impl CapturePlan {
    pub fn from_context(context: &ModuleContext) -> CoreResult<Self> {
        let mut helper = None;
        let mut tracks = Vec::new();
        let mut kinds = HashSet::new();
        for source in context.session_sources.iter() {
            let Some(kind) = CaptureKind::from_type(&source.instance.type_id) else {
                continue;
            };
            if !kinds.insert(kind) {
                return Err(CoreError::new(
                    "invalid_capture_selection",
                    "A session supports one microphone and one system capture track.",
                ));
            }
            let path = helper_path(&source.instance)?;
            if helper.as_ref().is_some_and(|previous| previous != &path) {
                return Err(CoreError::new(
                    "capture_helper_unavailable",
                    "Native tracks must use the same capture helper.",
                ));
            }
            helper = Some(path);
            let key = if kind == CaptureKind::Microphone {
                "inputDevice"
            } else {
                "loopbackDevice"
            };
            let device = if source.track.location.is_empty() {
                source
                    .instance
                    .settings
                    .get(key)
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
            } else {
                &source.track.location
            };
            if device.trim().is_empty()
                || device.len() > 1024
                || device.chars().any(char::is_control)
            {
                return Err(CoreError::new(
                    "invalid_capture_device",
                    "Select an available CoreAudio device before recording.",
                ));
            }
            tracks.push(CaptureTrack {
                id: source.track.id.clone(),
                kind,
                device: device.into(),
                queue_capacity: queue_capacity(&source.instance)?,
            });
        }
        let helper = helper.ok_or_else(|| {
            CoreError::new(
                "invalid_capture_selection",
                "The session has no native capture tracks.",
            )
        })?;
        if !tracks.iter().any(|track| track.id == context.track.id) {
            return Err(CoreError::new(
                "invalid_capture_selection",
                "The selected track is not part of this capture session.",
            ));
        }
        Ok(Self { helper, tracks })
    }
}

pub(crate) fn helper_path(instance: &PluginInstance) -> CoreResult<PathBuf> {
    let path = instance.resolve_path("helperPath")?;
    path.canonicalize().map_err(|_| {
        CoreError::new(
            "capture_helper_unavailable",
            "Build and configure the native capture helper executable.",
        )
    })
}

pub(crate) fn queue_capacity(instance: &PluginInstance) -> CoreResult<usize> {
    let capacity = match instance.settings.get("queueCapacity") {
        None => 32,
        Some(value) => value
            .as_u64()
            .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
            .ok_or_else(|| {
                CoreError::new("invalid_configuration", "queueCapacity must be an integer.")
            })?,
    };
    if !(2..=256).contains(&capacity) {
        return Err(CoreError::new(
            "invalid_configuration",
            "queueCapacity requires 2–256 frames.",
        ));
    }
    Ok(capacity as usize)
}
