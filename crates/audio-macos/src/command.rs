use crate::{CaptureDiscovery, CaptureKind, protocol};
use sonatry_core::{CoreError, CoreResult};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, BufReader},
    process::Command,
};
use tokio_util::sync::CancellationToken;

/// Enumerates connected native devices and reads permission status without recording.
pub async fn discover_devices(
    helper: &Path,
    kind: CaptureKind,
    cancel: &CancellationToken,
) -> CoreResult<CaptureDiscovery> {
    execute(helper, "devices", kind, cancel).await
}

/// Requests microphone access; system audio prompts only when capture starts.
pub async fn request_permission(
    helper: &Path,
    kind: CaptureKind,
    cancel: &CancellationToken,
) -> CoreResult<CaptureDiscovery> {
    execute(helper, "permission", kind, cancel).await
}

async fn execute(
    helper: &Path,
    operation: &str,
    kind: CaptureKind,
    cancel: &CancellationToken,
) -> CoreResult<CaptureDiscovery> {
    let mut child = Command::new(helper)
        .arg(operation)
        .arg(kind.name())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| {
            CoreError::new(
                "capture_helper_unavailable",
                "The native capture helper could not be launched.",
            )
        })?;
    let mut stderr = child.stderr.take().ok_or_else(|| {
        CoreError::new(
            "capture_helper_unavailable",
            "The native capture error pipe was not created.",
        )
    })?;
    let stderr_task = tokio::spawn(async move {
        let mut bytes = [0_u8; 8192];
        while let Ok(count) = stderr.read(&mut bytes).await {
            if count == 0 {
                break;
            }
        }
    });
    let stdout = child.stdout.take().ok_or_else(|| {
        CoreError::new(
            "capture_helper_unavailable",
            "The native capture output pipe was not created.",
        )
    })?;
    let action = async {
        let mut reader = BufReader::new(stdout);
        let mut pending = Vec::new();
        let line = protocol::read_line(&mut reader, &mut pending)
            .await?
            .ok_or_else(|| {
                CoreError::new(
                    "capture_helper_failed",
                    "The native capture command returned no response.",
                )
            })?;
        let exit = child.wait().await.map_err(|_| {
            CoreError::new(
                "capture_helper_failed",
                "The native capture command could not be reaped.",
            )
        })?;
        if !exit.success() {
            return Err(CoreError::new(
                "capture_helper_failed",
                "Native device discovery or permission request failed.",
            ));
        }
        serde_json::from_slice(&line).map_err(|_| {
            CoreError::new(
                "capture_protocol_error",
                "The native capture command returned an invalid response.",
            )
        })
    };
    let result = tokio::select! {
        biased;
        _=cancel.cancelled()=>Err(CoreError::canceled()),
        result=tokio::time::timeout(Duration::from_secs(if operation=="permission" {300} else {60}),action)=>result.unwrap_or_else(|_|Err(CoreError::new("capture_command_timeout","The native capture command timed out."))),
    };
    if result.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    stderr_task.abort();
    let _ = stderr_task.await;
    result
}
