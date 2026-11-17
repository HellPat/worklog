use super::*;

#[test]
fn opus_keeps_exact_duration_across_packet_boundaries_and_flushes_on_drop() -> Result<()> {
    let directory = tempfile::tempdir()?;
    for count in [0, 1, 216, 217, 319, 320, 321, 16_017, 32_000] {
        let path = directory.path().join(format!("{count}.opus"));
        let input: Vec<i16> = (0..count)
            .map(|i| ((i as f32 / 7.).sin() * 10_000.) as i16)
            .collect();
        {
            let mut writer = OpusWriter::new(File::create(&path)?)?;
            for chunk in input.chunks(137) {
                writer.write_pcm(
                    &chunk
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect::<Vec<_>>(),
                )?;
            }
            // Exercise the same error-unwind finalization used by capture.
        }
        let decoded = prepare_wav(&path)?;
        let reader = hound::WavReader::open(decoded.path())?;
        assert_eq!(reader.duration() as usize, count, "{count}");
        assert_eq!(reader.spec().sample_rate, SAMPLE_RATE);
        if count > 16_000 {
            assert!(
                reader
                    .into_samples::<i16>()
                    .map(|v| v.unwrap().unsigned_abs() as u64)
                    .sum::<u64>()
                    > 1_000_000
            );
        }
    }
    Ok(())
}

#[test]
fn real_speech_is_small_and_has_valid_ogg_headers_and_final_granule() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/asr/spoken.wav");
    let fixture = if fixture.exists() {
        fixture
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/asr/spoken.wav")
    };
    let mut source = hound::WavReader::open(&fixture)?;
    let samples = source
        .samples::<i16>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let path = directory.path().join("speech.opus");
    let mut writer = OpusWriter::new(File::create(&path)?)?;
    assert_eq!(writer.encoder.get_bitrate()?, opus::Bitrate::Bits(20_000));
    assert!(writer.encoder.get_vbr()?);
    assert!(!writer.encoder.get_vbr_constraint()?);
    writer.write_pcm(
        &samples
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )?;
    writer.finish()?;
    writer.finish()?;
    assert!(writer.write_pcm(&[0, 0]).is_err());
    assert!(std::fs::metadata(&path)?.len() < std::fs::metadata(&fixture)?.len() / 4);
    let mut packets = PacketReader::new(File::open(&path)?);
    let header = packets.read_packet_expected()?;
    assert!(header.data.starts_with(b"OpusHead\x01\x01"));
    assert_eq!(
        u32::from_le_bytes(header.data[12..16].try_into()?),
        SAMPLE_RATE
    );
    let mut final_granule = 0;
    while let Some(packet) = packets.read_packet()? {
        if packet.last_in_stream() {
            final_granule = packet.absgp_page();
        }
    }
    assert_eq!(
        final_granule,
        samples.len() as u64 * 3 + u64::from(writer.skip)
    );
    let decoded = prepare_wav(&path)?;
    assert_eq!(
        hound::WavReader::open(decoded.path())?.duration() as usize,
        samples.len()
    );
    Ok(())
}

#[test]
fn malformed_and_unfinished_recordings_fail_without_becoming_importable() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("unfinished.opus");
    let mut writer = OpusWriter::new(File::create(&path)?)?;
    assert!(writer.write_pcm(&[0]).is_err());
    writer.write_pcm(&vec![0; 32_000])?;
    assert!(
        prepare_wav(&path)
            .unwrap_err()
            .to_string()
            .contains("not finalized")
    );
    writer.finish()?;
    assert_eq!(
        hound::WavReader::open(prepare_wav(&path)?.path())?.duration(),
        16_000
    );
    let invalid = directory.path().join("invalid.opus");
    std::fs::write(&invalid, b"OggSbroken")?;
    assert!(prepare_wav(&invalid).is_err());
    let wav = directory.path().join("old.wav");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(
            if Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures")
                .exists()
            {
                "fixtures/asr/spoken.wav"
            } else {
                "../../fixtures/asr/spoken.wav"
            },
        ),
        &wav,
    )?;
    assert_eq!(prepare_wav(&wav)?.path(), wav);
    Ok(())
}

#[test]
fn output_errors_propagate() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    assert!(
        OpusWriter::new(Broken)
            .err()
            .unwrap()
            .to_string()
            .contains("disk full")
    );
}

#[test]
fn disk_failure_during_capture_returns_an_error_and_rejects_more_samples() -> Result<()> {
    struct Disk {
        flushes: usize,
    }
    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.flushes += 1;
            if self.flushes > 1 {
                Err(std::io::Error::other("disk full"))
            } else {
                Ok(())
            }
        }
    }
    let mut writer = OpusWriter::new(Disk { flushes: 0 })?;
    assert!(
        writer
            .write_pcm(&vec![0; 32_000])
            .unwrap_err()
            .to_string()
            .contains("disk full")
    );
    assert!(
        writer
            .write_pcm(&[0, 0])
            .unwrap_err()
            .to_string()
            .contains("finalized")
    );
    Ok(())
}

#[test]
#[ignore = "independent FFmpeg decoder check; requires installed ffmpeg, no capture or playback"]
fn independent_decoder_accepts_duration_and_padding_for_short_and_long_files() -> Result<()> {
    let directory = tempfile::tempdir()?;
    for count in [1, 217, 320, 321, 32_017] {
        let path = directory.path().join("check.opus");
        let mut writer = OpusWriter::new(File::create(&path)?)?;
        let pcm: Vec<u8> = (0..count)
            .flat_map(|i| (((i as f32 / 9.).sin() * 8_000.) as i16).to_le_bytes())
            .collect();
        writer.write_pcm(&pcm)?;
        writer.finish()?;
        let output = std::process::Command::new("/opt/homebrew/bin/ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(&path)
            // Decode at the native Opus clock rate. FFmpeg's resampler may
            // discard a sub-filter-length recording (e.g. one 16 kHz sample).
            .args(["-ar", "48000", "-ac", "1", "-f", "s16le", "-"])
            .output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout.len(), count * 3 * 2, "{count}");
    }
    Ok(())
}
