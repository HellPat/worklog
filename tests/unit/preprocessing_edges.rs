use super::*;

struct Outcome {
    result: Result<()>,
    packets: Vec<std::result::Result<Vec<u8>, String>>,
    queued: usize,
    processed: usize,
    overflow: bool,
}
fn process(
    input: Vec<std::result::Result<Vec<f32>, String>>,
    directory: Option<PathBuf>,
    retaining: bool,
    muted: bool,
    processed: usize,
    disconnected: bool,
) -> Outcome {
    let (raw_tx, raw_rx) = mpsc::channel();
    let samples = input
        .iter()
        .filter_map(|packet| packet.as_ref().ok())
        .map(Vec::len)
        .sum();
    for packet in input {
        raw_tx
            .send(packet.map(|samples| CapturedAudio {
                samples,
                captured: Instant::now(),
            }))
            .unwrap();
    }
    drop(raw_tx);
    let (tx, rx) = mpsc::channel();
    let rx = (!disconnected).then_some(rx);
    let queued = AtomicUsize::new(samples);
    let processed = AtomicUsize::new(processed);
    let overflow = AtomicBool::new(false);
    let result = preprocess_audio(
        raw_rx,
        &tx,
        &queued,
        &processed,
        &overflow,
        16_000,
        1,
        false,
        &AtomicBool::new(muted),
        &AtomicBool::new(retaining),
        &Levels::default(),
        None,
        directory,
        "microphone",
    );
    drop(tx);
    Outcome {
        result,
        packets: rx.map(|rx| rx.into_iter().collect()).unwrap_or_default(),
        queued: queued.load(Ordering::Relaxed),
        processed: processed.load(Ordering::Relaxed),
        overflow: overflow.load(Ordering::Relaxed),
    }
}

#[test]
fn empty_packets_do_not_create_fake_audio_and_muted_packets_are_silence() -> Result<()> {
    let empty = process(vec![Ok(vec![])], None, false, false, 0, false);
    empty.result?;
    assert!(empty.packets.is_empty());
    assert_eq!(
        (empty.queued, empty.processed, empty.overflow),
        (0, 0, false)
    );
    let directory = tempfile::tempdir()?;
    let muted = process(
        vec![Ok(vec![0.5; 320])],
        Some(directory.path().to_owned()),
        true,
        true,
        0,
        false,
    );
    muted.result?;
    assert_eq!(muted.queued, 0);
    assert_eq!(muted.processed, 640);
    assert!(!muted.overflow);
    assert_eq!(muted.packets, [Ok(vec![0; 640])]);
    let files = std::fs::read_dir(directory.path())?.collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(files.len(), 1);
    let prepared = crate::audio_archive::prepare_wav(&files[0].path())?;
    let samples = hound::WavReader::open(prepared.path())?
        .samples::<i16>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(samples, vec![0; 320]);
    Ok(())
}

#[test]
fn unavailable_retention_directory_stops_processing_before_unretained_audio_is_forwarded()
-> Result<()> {
    let directory = tempfile::tempdir()?;
    let blocked = directory.path().join("blocked");
    std::fs::write(&blocked, b"file, not directory")?;
    let outcome = process(
        vec![Ok(vec![0.1; 320])],
        Some(blocked.join("audio")),
        true,
        false,
        0,
        false,
    );
    assert!(outcome.result.is_err());
    assert!(outcome.packets.is_empty());
    assert_eq!(outcome.queued, 0);
    assert_eq!(outcome.processed, 0);
    assert!(!outcome.overflow);
    Ok(())
}

#[test]
fn queue_overflow_or_disconnection_retains_source_audio_and_rolls_back_the_reservation()
-> Result<()> {
    for disconnected in [false, true] {
        let directory = tempfile::tempdir()?;
        let reserved = if disconnected { 0 } else { echo::RATE * 2 * 35 };
        let outcome = process(
            vec![Ok(vec![0.25; 320])],
            Some(directory.path().to_owned()),
            true,
            false,
            reserved,
            disconnected,
        );
        assert!(
            outcome
                .result
                .unwrap_err()
                .to_string()
                .contains("Processed audio buffer overflow")
        );
        assert!(outcome.packets.is_empty());
        assert_eq!(outcome.queued, 0);
        assert_eq!(outcome.processed, reserved);
        assert!(outcome.overflow);
        let files = std::fs::read_dir(directory.path())?.collect::<std::io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 1);
        let prepared = crate::audio_archive::prepare_wav(&files[0].path())?;
        let samples = hound::WavReader::open(prepared.path())?
            .samples::<i16>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(samples.len(), 320);
    }
    Ok(())
}

#[test]
fn upstream_capture_errors_are_reported_without_fabricating_packets() {
    let outcome = process(
        vec![Err("Input stream disappeared".into())],
        None,
        false,
        false,
        17,
        false,
    );
    assert_eq!(
        outcome.result.unwrap_err().to_string(),
        "Input stream disappeared"
    );
    assert!(outcome.packets.is_empty());
    assert_eq!(
        (outcome.queued, outcome.processed, outcome.overflow),
        (0, 17, false)
    );
}

#[test]
fn retention_toggle_finalizes_each_opus_and_reenabling_starts_a_new_file() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut retention = AudioRetention {
        directory: Some(directory.path().to_owned()),
        source: "system audio".into(),
        writer: None,
    };
    retention.write(&100i16.to_le_bytes(), true)?;
    retention.write(&200i16.to_le_bytes(), false)?;
    assert!(retention.writer.is_none());
    retention.write(&300i16.to_le_bytes(), true)?;
    retention.finish()?;
    retention.finish()?;
    let files = std::fs::read_dir(directory.path())?.collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(files.len(), 2);
    let mut recordings = vec![];
    for file in files {
        assert!(file.file_name().to_string_lossy().contains("system-audio"));
        let prepared = crate::audio_archive::prepare_wav(&file.path())?;
        recordings.push(
            hound::WavReader::open(prepared.path())?
                .samples::<i16>()
                .collect::<std::result::Result<Vec<_>, _>>()?,
        );
    }
    recordings.sort();
    assert_eq!(recordings.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1]);
    let mut disabled = AudioRetention {
        directory: None,
        source: "microphone".into(),
        writer: None,
    };
    disabled.write(&[1, 2], true)?;
    assert!(disabled.writer.is_none());
    disabled.finish()?;
    Ok(())
}

#[test]
fn nonfinite_device_samples_cannot_poison_the_input_or_output_meter() {
    let levels = Levels::default();
    levels.update(
        false,
        &[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 2., -2.],
    );
    levels.update(true, &[f32::NAN, f32::INFINITY]);
    let (input, output) = levels.values();
    assert!((input - (2f32 / 5.).sqrt()).abs() < 0.0001);
    assert_eq!(output, 0.);
    assert!(input.is_finite() && output.is_finite());
}

#[test]
fn a_readonly_retention_directory_reports_file_creation_failure_and_remains_retryable() -> Result<()>
{
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let mut retention = AudioRetention {
        directory: Some(directory.path().to_owned()),
        source: "microphone".into(),
        writer: None,
    };
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o500))?;
    let result = retention.write(&100i16.to_le_bytes(), true);
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    assert!(
        result.is_err(),
        "A readonly recording folder silently accepted retained audio"
    );
    assert!(retention.writer.is_none());
    retention.write(&100i16.to_le_bytes(), true)?;
    retention.finish()?;
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
    Ok(())
}
