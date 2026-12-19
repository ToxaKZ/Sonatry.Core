use crate::{
    capture_plan::CapturePlan, frame_counter::FrameCounter, message::CaptureMessage, protocol,
};
use sonatry_core::{AudioFrame, CoreError, CoreResult};
use std::{collections::HashMap, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::mpsc,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

pub(crate) async fn capture(
    plan: &CapturePlan,
    senders: &HashMap<String, mpsc::Sender<AudioFrame>>,
    cancel: &CancellationToken,
    stop: &CancellationToken,
) -> CoreResult<()> {
    let mut command = Command::new(&plan.helper);
    command
        .arg("capture")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for track in &plan.tracks {
        command
            .arg(format!("--{}-device", track.kind.name()))
            .arg(&track.device)
            .arg(format!("--{}-track", track.kind.name()))
            .arg(&track.id);
    }
    let mut child = command.spawn().map_err(|_| {
        CoreError::new(
            "capture_helper_unavailable",
            "The native capture helper could not be launched.",
        )
    })?;
    let mut stderr = child.stderr.take().ok_or_else(|| {
        CoreError::new(
            "capture_helper_unavailable",
            "The capture error pipe was not created.",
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
    let result = match (child.stdin.take(), child.stdout.take()) {
        (Some(mut stdin), Some(stdout)) => stream(&mut stdin, stdout, senders, cancel, stop).await,
        _ => Err(CoreError::new(
            "capture_helper_unavailable",
            "The capture input/output pipes were not created.",
        )),
    };
    if result.is_err() {
        let _ = child.kill().await;
    }
    let exit = tokio::select! {
        _=cancel.cancelled()=>{let _=child.kill().await;child.wait().await},
        result=tokio::time::timeout(Duration::from_secs(10),child.wait())=>match result {
            Ok(status)=>status,
            Err(_)=>{let _=child.kill().await;child.wait().await},
        },
    };
    stderr_task.abort();
    let _ = stderr_task.await;
    result?;
    if cancel.is_cancelled() {
        return Err(CoreError::canceled());
    }
    let exit = exit.map_err(|_| {
        CoreError::new(
            "capture_failed",
            "The native capture process could not be reaped.",
        )
    })?;
    if !exit.success() {
        return Err(CoreError::new(
            if exit.code() == Some(76) {
                "capture_overrun"
            } else {
                "capture_failed"
            },
            "The native capture process failed.",
        ));
    }
    Ok(())
}

async fn stream(
    stdin: &mut ChildStdin,
    stdout: ChildStdout,
    senders: &HashMap<String, mpsc::Sender<AudioFrame>>,
    cancel: &CancellationToken,
    stop: &CancellationToken,
) -> CoreResult<()> {
    let mut reader = BufReader::new(stdout);
    let mut pending = Vec::new();
    let mut counters = senders
        .keys()
        .map(|id| (id.clone(), FrameCounter::default()))
        .collect::<HashMap<_, _>>();
    let startup_deadline = Instant::now() + Duration::from_secs(300);
    let mut deadline = startup_deadline;
    let mut ready = false;
    let mut stopping = false;
    loop {
        let line = tokio::select! {
            biased;
            _=cancel.cancelled()=>return Err(CoreError::canceled()),
            _=stop.cancelled(),if !stopping=>{
                stdin.write_all(b"stop\n").await.map_err(|_|CoreError::new("capture_control_failed","The capture stop command could not be delivered."))?;
                stdin.flush().await.map_err(|_|CoreError::new("capture_control_failed","The capture stop command could not be flushed."))?;
                stopping=true;deadline=Instant::now()+Duration::from_secs(10);continue;
            },
            _=tokio::time::sleep_until(deadline),if !ready || stopping=>return Err(CoreError::new(if stopping {"capture_stop_timeout"} else {"capture_start_timeout"},"The native capture helper did not finish its operation in time.")),
            line=protocol::read_line(&mut reader,&mut pending)=>line?,
        };
        let Some(line) = line else {
            if !ready {
                return Err(CoreError::new(
                    "capture_start_failed",
                    "The capture helper exited before becoming ready.",
                ));
            }
            if !stopping && !stop.is_cancelled() {
                return Err(CoreError::new(
                    "capture_device_lost",
                    "Native capture ended before a stop request.",
                ));
            }
            return Ok(());
        };
        match protocol::message(&line)? {
            CaptureMessage::Ready {
                sample_rate,
                channels,
            } => {
                if ready || sample_rate != 16000 || channels != 1 {
                    return Err(CoreError::new(
                        "capture_protocol_error",
                        "The helper returned invalid readiness or audio format.",
                    ));
                }
                ready = true;
            }
            CaptureMessage::Frame {
                track_id,
                sequence,
                position_samples,
                samples,
            } => {
                if !ready {
                    return Err(CoreError::new(
                        "capture_protocol_error",
                        "The helper emitted audio before readiness.",
                    ));
                }
                let counter = counters.get_mut(&track_id).ok_or_else(|| {
                    CoreError::new(
                        "capture_protocol_error",
                        "The helper returned an unknown track.",
                    )
                })?;
                let frame = protocol::frame(sequence, position_samples, &samples, counter)?;
                let sender = senders.get(&track_id).ok_or_else(|| {
                    CoreError::new(
                        "capture_protocol_error",
                        "The helper returned an unknown track.",
                    )
                })?;
                let queue_deadline = if stopping {
                    deadline
                } else {
                    Instant::now() + Duration::from_secs(8)
                };
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(CoreError::canceled()),
                    _ = tokio::time::sleep_until(queue_deadline) => return Err(CoreError::new(
                        "capture_overrun",
                        "The live audio queue did not drain before its deadline.",
                    )),
                    result = sender.send(frame) => result.map_err(|_| CoreError::new(
                        "capture_consumer_closed",
                        "A capture track consumer closed before recording ended.",
                    ))?,
                }
            }
            CaptureMessage::Error { code, message } => {
                if code.is_empty() || code.len() > 128 || message.len() > 4096 {
                    return Err(CoreError::new(
                        "capture_protocol_error",
                        "The helper returned an invalid error envelope.",
                    ));
                }
                return Err(CoreError::new(code, message));
            }
        }
    }
}
