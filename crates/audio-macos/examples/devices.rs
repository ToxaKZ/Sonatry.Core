use sonatry_audio_macos::{CaptureKind, discover_devices};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let helper = std::env::args().nth(1).ok_or(
        "Usage: cargo run -p sonatry-audio-macos --example devices -- /path/to/capture-helper",
    )?;
    let cancel = CancellationToken::new();
    let microphone = discover_devices(
        std::path::Path::new(&helper),
        CaptureKind::Microphone,
        &cancel,
    )
    .await?;
    let system =
        discover_devices(std::path::Path::new(&helper), CaptureKind::System, &cancel).await?;
    println!(
        "{}",
        serde_json::json!({"microphoneCount":microphone.devices.len(),"systemCount":system.devices.len(),"microphonePermission":microphone.permission.state,"systemPermission":system.permission.state})
    );
    Ok(())
}
