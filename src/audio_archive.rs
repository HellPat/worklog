//! Local Ogg Opus retention. Live recognition continues to receive PCM.
use anyhow::{Context, Result, ensure};
use ogg::{PacketReader, PacketWriteEndInfo as End, PacketWriter};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const SAMPLE_RATE: u32 = 16_000;
pub const BITRATE: i32 = 20_000;
const FRAME: usize = 320;

/// Writes bounded 20 ms frames and flushes an Ogg page every second.
/// Finalization includes codec delay and trims padding through the final granule.
pub struct OpusWriter<W: Write> {
    encoder: opus::Encoder,
    packets: PacketWriter<'static, W>,
    frame: [i16; FRAME],
    pending: usize,
    samples: u64,
    frames: u64,
    skip: u16,
    finished: bool,
}
impl<W: Write> OpusWriter<W> {
    pub fn new(output: W) -> Result<Self> {
        let mut encoder =
            opus::Encoder::new(SAMPLE_RATE, opus::Channels::Mono, opus::Application::Audio)?;
        encoder.set_bitrate(opus::Bitrate::Bits(BITRATE))?;
        encoder.set_vbr(true)?;
        encoder.set_vbr_constraint(false)?;
        encoder.set_complexity(10)?;
        let skip = u16::try_from(encoder.get_lookahead()? * 3)?;
        let mut packets = PacketWriter::new(output);
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend(skip.to_le_bytes());
        head.extend(SAMPLE_RATE.to_le_bytes());
        head.extend([0, 0, 0]); // Unity output gain; mono channel mapping family 0.
        packets.write_packet(head, 1, End::EndPage, 0)?;
        let vendor = b"Worklog";
        let mut tags = b"OpusTags".to_vec();
        tags.extend((vendor.len() as u32).to_le_bytes());
        tags.extend(vendor);
        tags.extend(0_u32.to_le_bytes());
        packets.write_packet(tags, 1, End::EndPage, 0)?;
        packets.inner_mut().flush()?;
        Ok(Self {
            encoder,
            packets,
            frame: [0; FRAME],
            pending: 0,
            samples: 0,
            frames: 0,
            skip,
            finished: false,
        })
    }
    pub fn write_pcm(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(!self.finished, "Audio file is already finalized");
        ensure!(bytes.len().is_multiple_of(2), "Incomplete PCM sample");
        for bytes in bytes.chunks_exact(2) {
            self.frame[self.pending] = i16::from_le_bytes([bytes[0], bytes[1]]);
            self.pending += 1;
            self.samples += 1;
            if self.pending == FRAME {
                if let Err(error) = self.packet(false) {
                    self.finished = true;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    fn packet(&mut self, last: bool) -> Result<()> {
        let data = self.encoder.encode_vec(&self.frame, 1275)?;
        self.frames += 1;
        let end = if last {
            End::EndStream
        } else if self.frames.is_multiple_of(50) {
            End::EndPage
        } else {
            End::NormalPacket
        };
        let granule = if last {
            self.samples * 3 + u64::from(self.skip)
        } else {
            self.frames * FRAME as u64 * 3
        };
        self.packets.write_packet(data, 1, end, granule)?;
        if end != End::NormalPacket {
            self.packets.inner_mut().flush()?;
        }
        self.frame.fill(0);
        self.pending = 0;
        Ok(())
    }
    pub fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        // Mark before I/O so a failed write is not replayed by Drop.
        self.finished = true;
        let remaining = self.pending + usize::from(self.skip) / 3;
        let count = remaining.div_ceil(FRAME).max(1);
        for index in 0..count {
            self.packet(index + 1 == count)?;
        }
        self.packets.inner_mut().flush()?;
        Ok(())
    }
}
impl<W: Write> Drop for OpusWriter<W> {
    fn drop(&mut self) {
        // Preserve the last partial frame on upstream capture/ASR errors, too.
        let _ = self.finish();
    }
}

/// Keeps existing WAV imports working; compressed imports use a temporary WAV.
#[derive(Debug)]
pub struct PreparedAudio {
    path: PathBuf,
    _temporary: Option<tempfile::TempDir>,
}
impl PreparedAudio {
    pub fn path(&self) -> &Path {
        &self.path
    }
}
pub fn prepare_wav(path: &Path) -> Result<PreparedAudio> {
    let mut magic = [0; 4];
    File::open(path)?.read_exact(&mut magic)?;
    if &magic != b"OggS" {
        return Ok(PreparedAudio {
            path: path.to_owned(),
            _temporary: None,
        });
    }
    let directory = tempfile::tempdir()?;
    let output = directory.path().join("decoded.wav");
    decode_to_wav(path, &output)?;
    Ok(PreparedAudio {
        path: output,
        _temporary: Some(directory),
    })
}

/// Decode at the Opus clock rate before trimming delay/padding and downsampling.
/// Memory stays bounded even for an all-day recording.
pub fn decode_to_wav(input: &Path, output: &Path) -> Result<()> {
    let mut packets = PacketReader::new(File::open(input)?);
    let head = packets.read_packet_expected()?;
    ensure!(
        head.data.len() == 19
            && head.data.starts_with(b"OpusHead")
            && head.data[8] == 1
            && head.data[18] == 0,
        "Unsupported Ogg Opus header"
    );
    let channels = match head.data[9] {
        1 => opus::Channels::Mono,
        2 => opus::Channels::Stereo,
        _ => anyhow::bail!("Unsupported Opus channel count"),
    };
    let count = usize::from(head.data[9]);
    let skip = u64::from(u16::from_le_bytes([head.data[10], head.data[11]]));
    let serial = head.stream_serial();
    let tags = packets.read_packet_expected()?;
    ensure!(
        tags.stream_serial() == serial && tags.data.starts_with(b"OpusTags"),
        "Missing Opus tags"
    );
    let mut decoder = opus::Decoder::new(48_000, channels)?;
    decoder.set_gain(i32::from(i16::from_le_bytes([
        head.data[16],
        head.data[17],
    ])))?;
    let mut wav = hound::WavWriter::create(
        output,
        hound::WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    let mut buffer = vec![0i16; 5760 * count];
    let mut position = 0u64;
    let mut ended = false;
    while let Some(packet) = packets.read_packet()? {
        ensure!(
            packet.stream_serial() == serial && !ended,
            "Multiple Opus streams are not supported"
        );
        let frames = decoder.decode(&packet.data, &mut buffer, false)?;
        let limit = if packet.last_in_stream() {
            packet.absgp_page()
        } else {
            u64::MAX
        };
        if packet.last_in_stream() {
            ensure!(
                limit >= skip && limit >= position && limit <= position + frames as u64,
                "Invalid final Opus timestamp"
            );
            ended = true;
        }
        for frame in buffer[..frames * count].chunks_exact(count) {
            if position >= skip && position < limit && (position - skip) % 3 == 2 {
                let sample = frame.iter().map(|v| i32::from(*v)).sum::<i32>() / count as i32;
                wav.write_sample(sample as i16)?;
            }
            position += 1;
        }
    }
    ensure!(
        ended,
        "Opus recording is not finalized; stop recording before importing"
    );
    wav.finalize().context("Could not finish decoded audio")
}

#[cfg(test)]
#[path = "../tests/unit/audio_archive.rs"]
mod tests;
