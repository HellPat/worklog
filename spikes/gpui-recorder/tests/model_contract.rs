//! Opt-in E2E with real local models, sensor processes, and storage. No audio devices.
use anyhow::Result;
use cucumber::{World, then, when};
#[allow(dead_code)]
#[path = "support/sensor_scenarios.rs"]
mod checks;
#[derive(Debug, Default, World)]
struct Models {
    verified: bool,
}
#[when("a 20 kbps Opus recording is imported with the local Whisper model")]
fn compressed_import(world: &mut Models) -> Result<()> {
    use team_up_gpui_spike::{audio_archive::OpusWriter, slices::audio::import};
    let directory = tempfile::tempdir()?;
    let path = directory
        .path()
        .join("2026-11-16_15-00-00-microphone-fixture.opus");
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/asr/spoken.wav");
    let mut input = hound::WavReader::open(fixture)?;
    let samples = input
        .samples::<i16>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut encoder = OpusWriter::new(std::fs::File::create(&path)?)?;
    encoder.write_pcm(
        &samples
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )?;
    encoder.finish()?;
    let (start, start_source) =
        import::detected_start(&path)?.ok_or_else(|| anyhow::anyhow!("Missing start"))?;
    let request = import::Request {
        file: path,
        start,
        start_source,
        from: None,
        to: None,
        source: "microphone".into(),
        language: "en".into(),
        replace: false,
        transcript_json: None,
    };
    let database = directory.path().join("worklog.sqlite");
    let report = import::import_with(&request, &database, import::recognize)?;
    anyhow::ensure!(report.status == "imported" && report.messages > 0);
    let store = team_up_gpui_spike::Store::open_view(&database)?;
    let text = store
        .utterances()?
        .iter()
        .map(|v| v.text.clone())
        .collect::<Vec<_>>()
        .join(" ");
    for message in store.utterances()? {
        let segment = store.segment_for_message(message.id)?;
        anyhow::ensure!(segment.start >= start && segment.end > segment.start);
    }
    anyhow::ensure!(
        text.to_lowercase().contains("meeting"),
        "Compressed fixture was not understood: {text}"
    );
    let repeated = import::import_with(&request, &database, |_, _, _| {
        anyhow::bail!("Duplicate recognition")
    })?;
    anyhow::ensure!(repeated.status == "already_imported");
    world.verified = true;
    Ok(())
}
#[when(
    regex = r"^the (Nemotron|Whisper|Parakeet) engine receives fixture audio through its sensor$"
)]
fn transcribe(world: &mut Models, engine: String) -> Result<()> {
    use team_up_gpui_spike::local_audio::ModelChoice;
    let choice = match engine.as_str() {
        "Nemotron" => ModelChoice::Nemotron,
        "Whisper" => ModelChoice::Whisper,
        "Parakeet" => ModelChoice::Parakeet,
        _ => anyhow::bail!("Unknown fixture engine"),
    };
    checks::real_fixture_for_model(choice)?;
    world.verified = true;
    Ok(())
}
#[then("final speech is stored once and reaches the GUI subscriber")]
fn verified(world: &mut Models) -> Result<()> {
    anyhow::ensure!(world.verified, "Fixture did not complete");
    Ok(())
}
#[then("compressed speech is stored once with its recording time")]
fn compressed_verified(world: &mut Models) -> Result<()> {
    verified(world)
}
fn main() -> Result<()> {
    tokio::runtime::Runtime::new()?.block_on(
        Models::cucumber()
            .max_concurrent_scenarios(1)
            .fail_on_skipped()
            .run_and_exit(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts/models.feature"),
            ),
    );
    Ok(())
}
