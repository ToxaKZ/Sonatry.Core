use crate::{frame_counter::FrameCounter, message::CaptureMessage};
use base64::{Engine, engine::general_purpose::STANDARD};
use sonatry_core::{AudioFrame, CoreError, CoreResult};
use std::sync::Arc;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

const MAX_LINE_BYTES: usize = 65536;

pub(crate) async fn read_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
) -> CoreResult<Option<Vec<u8>>> {
    loop {
        let buffer = reader.fill_buf().await.map_err(|_| {
            CoreError::new("capture_protocol_error", "The capture output pipe failed.")
        })?;
        if buffer.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Err(CoreError::new(
                    "capture_protocol_error",
                    "The capture helper returned an incomplete message.",
                ))
            };
        }
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let count = newline.unwrap_or(buffer.len());
        if line.len() + count > MAX_LINE_BYTES {
            return Err(CoreError::new(
                "capture_protocol_error",
                "Capture helper exceeded its message size limit.",
            ));
        }
        line.extend_from_slice(&buffer[..count]);
        reader.consume(count + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(Some(std::mem::take(line)));
        }
    }
}

pub(crate) fn message(line: &[u8]) -> CoreResult<CaptureMessage> {
    serde_json::from_slice(line).map_err(|_| {
        CoreError::new(
            "capture_protocol_error",
            "The capture helper returned an invalid message.",
        )
    })
}

pub(crate) fn frame(
    sequence: u64,
    position: u64,
    encoded: &str,
    counter: &mut FrameCounter,
) -> CoreResult<AudioFrame> {
    if sequence != counter.sequence || position != counter.samples {
        return Err(CoreError::new(
            "capture_discontinuity",
            "Capture helper dropped or reordered audio.",
        ));
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| {
        CoreError::new(
            "capture_protocol_error",
            "The capture helper returned invalid sample encoding.",
        )
    })?;
    if bytes.is_empty() || bytes.len() > 16384 || !bytes.len().is_multiple_of(4) {
        return Err(CoreError::new(
            "capture_protocol_error",
            "The capture helper returned an invalid frame size.",
        ));
    }
    let samples = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect::<Vec<_>>();
    if samples
        .iter()
        .any(|sample| !sample.is_finite() || !(-1.0..=1.0).contains(sample))
    {
        return Err(CoreError::new(
            "capture_protocol_error",
            "The capture helper returned invalid audio samples.",
        ));
    }
    counter.sequence = counter.sequence.checked_add(1).ok_or_else(|| {
        CoreError::new("capture_discontinuity", "The capture sequence overflowed.")
    })?;
    counter.samples = counter
        .samples
        .checked_add(samples.len() as u64)
        .ok_or_else(|| {
            CoreError::new(
                "capture_discontinuity",
                "The capture sample position overflowed.",
            )
        })?;
    Ok(AudioFrame {
        start_sample: position,
        sample_rate: 16000,
        channels: 1,
        samples: Arc::new(samples),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn message_reader_bounds_partial_and_oversized_lines() {
        assert_eq!(
            read_line(&mut &b"abc\nrest"[..], &mut Vec::new())
                .await
                .unwrap(),
            Some(b"abc".to_vec())
        );
        assert_eq!(
            read_line(&mut &b"incomplete"[..], &mut Vec::new())
                .await
                .unwrap_err()
                .code,
            "capture_protocol_error"
        );
        assert_eq!(
            read_line(&mut &vec![b'x'; 65537][..], &mut Vec::new())
                .await
                .unwrap_err()
                .code,
            "capture_protocol_error"
        );
    }

    #[tokio::test]
    async fn partial_message_survives_cancellation_of_a_read() {
        use tokio::io::AsyncWriteExt;
        let (mut input, output) = tokio::io::duplex(128);
        let mut reader = tokio::io::BufReader::new(output);
        let mut pending = Vec::new();
        input.write_all(b"first half").await.unwrap();
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                read_line(&mut reader, &mut pending)
            )
            .await
            .is_err()
        );
        input.write_all(b" second half\n").await.unwrap();
        assert_eq!(
            read_line(&mut reader, &mut pending).await.unwrap(),
            Some(b"first half second half".to_vec())
        );
    }

    #[test]
    fn frame_decoder_checks_sequence_position_size_and_samples() {
        let encoded = STANDARD.encode(
            [0.25_f32, -0.5]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let mut counter = FrameCounter::default();
        assert_eq!(
            &*frame(0, 0, &encoded, &mut counter).unwrap().samples,
            &[0.25, -0.5]
        );
        assert_eq!(
            frame(2, 2, &encoded, &mut counter).unwrap_err().code,
            "capture_discontinuity"
        );
        assert_eq!(
            frame(1, 99, &encoded, &mut counter).unwrap_err().code,
            "capture_discontinuity"
        );
        let invalid = STANDARD.encode(f32::NAN.to_le_bytes());
        assert_eq!(
            frame(1, 2, &invalid, &mut counter).unwrap_err().code,
            "capture_protocol_error"
        );
    }
}
