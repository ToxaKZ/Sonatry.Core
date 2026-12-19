use serde::Deserialize;
use sonatry_core::{CoreError, CoreResult};
use std::{io, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

pub(super) struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

#[derive(Deserialize)]
pub(super) struct Transcript {
    pub(super) text: String,
    pub(super) language: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Reply {
    Ready,
    Transcript(Transcript),
    Error { message: String },
}

impl Worker {
    pub(super) async fn start(
        python: &Path,
        model: &Path,
        language: &str,
        threads: u64,
    ) -> CoreResult<Self> {
        let mut child = Command::new(python)
            .args(["-I", "-u", "-c", include_str!("worker.py")])
            .arg(model)
            .arg(language)
            .arg(threads.to_string())
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(worker_io)?;
        let input = child.stdin.take().ok_or_else(missing_pipe)?;
        let output = BufReader::new(child.stdout.take().ok_or_else(missing_pipe)?);
        let mut worker = Self {
            child,
            input,
            output,
        };
        match worker.read_reply().await? {
            Reply::Ready => Ok(worker),
            Reply::Error { message } => Err(CoreError::new("model_load_failed", message)),
            Reply::Transcript(_) => Err(unexpected_reply()),
        }
    }

    pub(super) async fn transcribe(&mut self, samples: &[f32]) -> CoreResult<Transcript> {
        let mut request = Vec::with_capacity(4 + samples.len() * 4);
        request.extend((samples.len() as u32).to_le_bytes());
        request.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        timeout(Duration::from_secs(5), self.input.write_all(&request))
            .await
            .map_err(|_| {
                CoreError::new(
                    "recognition_timeout",
                    "Whisper Transformers did not read the PCM block.",
                )
            })?
            .map_err(worker_io)?;
        match self.read_reply().await? {
            Reply::Transcript(transcript) => Ok(transcript),
            Reply::Error { message } => Err(CoreError::new("recognition_failed", message)),
            Reply::Ready => Err(unexpected_reply()),
        }
    }

    async fn read_reply(&mut self) -> CoreResult<Reply> {
        let mut line = Vec::new();
        timeout(
            Duration::from_secs(120),
            (&mut self.output).take(65_536).read_until(b'\n', &mut line),
        )
        .await
        .map_err(|_| {
            CoreError::new(
                "recognition_timeout",
                "Whisper Transformers did not respond within 120 seconds.",
            )
        })?
        .map_err(worker_io)?;
        if line.last() != Some(&b'\n') {
            return Err(CoreError::new(
                "recognition_failed",
                "Whisper Transformers exited or returned an incomplete reply.",
            ));
        }
        serde_json::from_slice(&line)
            .map_err(|error| CoreError::new("recognition_failed", error.to_string()))
    }

    pub(super) async fn finish(mut self) -> CoreResult<()> {
        drop(self.input);
        let status = timeout(Duration::from_secs(5), self.child.wait())
            .await
            .map_err(|_| {
                CoreError::new("recognition_timeout", "Whisper Transformers did not exit.")
            })?
            .map_err(worker_io)?;
        if !status.success() {
            return Err(CoreError::new(
                "recognition_failed",
                format!("Whisper Transformers exited with {status}."),
            ));
        }
        Ok(())
    }
}

fn unexpected_reply() -> CoreError {
    CoreError::new(
        "recognition_failed",
        "Whisper Transformers sent an unexpected reply.",
    )
}

fn missing_pipe() -> CoreError {
    CoreError::new("asr_worker_io", "Whisper Transformers pipe is missing.")
}

fn worker_io(error: io::Error) -> CoreError {
    CoreError::new("asr_worker_io", format!("Whisper Transformers: {error}"))
}
