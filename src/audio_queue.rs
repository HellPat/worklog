//! A bounded in-memory ASR queue that spills to a private temporary file.
//! Capture and raw retention keep running while inference catches up.
use anyhow::{Context, Result};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
#[derive(Default)]
struct Disk {
    file: Option<tempfile::NamedTempFile>,
    pending: usize,
    end: u64,
}
pub struct Spool {
    memory: Arc<AtomicUsize>,
    budget: usize,
    disk: Mutex<Disk>,
}
pub struct Audio {
    bytes: Vec<u8>,
    charged: usize,
    disk: Option<(Arc<Spool>, u64, usize)>,
    memory: Arc<AtomicUsize>,
}
impl Spool {
    pub fn new(budget: usize) -> Arc<Self> {
        Arc::new(Self {
            memory: Arc::default(),
            budget,
            disk: Mutex::default(),
        })
    }
    pub fn push(self: &Arc<Self>, bytes: Vec<u8>) -> Result<Audio> {
        let count = bytes.len();
        let previous = self.memory.fetch_add(count, Ordering::Relaxed);
        if previous.saturating_add(count) <= self.budget {
            return Ok(Audio {
                bytes,
                charged: count,
                disk: None,
                memory: self.memory.clone(),
            });
        }
        self.memory.fetch_sub(count, Ordering::Relaxed);
        let mut disk = self
            .disk
            .lock()
            .map_err(|_| anyhow::anyhow!("Audio backlog lock failed"))?;
        if disk.file.is_none() {
            disk.file = Some(
                tempfile::Builder::new()
                    .prefix("worklog-audio-backlog-")
                    .tempfile()?,
            );
        }
        let offset = disk.end;
        let file = disk
            .file
            .as_mut()
            .context("Audio backlog file is unavailable")?;
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(&bytes)
            .context("Cannot save queued transcription audio; check free disk space")?;
        disk.end += count as u64;
        disk.pending += 1;
        Ok(Audio {
            bytes: Vec::new(),
            charged: 0,
            disk: Some((self.clone(), offset, count)),
            memory: self.memory.clone(),
        })
    }
}
impl Audio {
    pub fn read(mut self) -> Result<Vec<u8>> {
        if let Some((spool, offset, len)) = &self.disk {
            let mut disk = spool
                .disk
                .lock()
                .map_err(|_| anyhow::anyhow!("Audio backlog lock failed"))?;
            let file = disk
                .file
                .as_mut()
                .context("Audio backlog file is missing")?;
            file.seek(SeekFrom::Start(*offset))?;
            let mut bytes = vec![0; *len];
            file.read_exact(&mut bytes)?;
            Ok(bytes)
        } else {
            Ok(std::mem::take(&mut self.bytes))
        }
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        self.memory.fetch_sub(self.charged, Ordering::Relaxed);
        if let Some((spool, _, _)) = &self.disk {
            if let Ok(mut disk) = spool.disk.lock() {
                disk.pending = disk.pending.saturating_sub(1);
                if disk.pending == 0 {
                    if let Some(file) = &mut disk.file {
                        let _ = file.as_file_mut().set_len(0);
                    }
                    disk.end = 0;
                }
            }
        }
    }
}
#[cfg(test)]
#[path = "../tests/unit/audio_backlog.rs"]
mod failure_contracts;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_asr_spills_without_losing_audio_or_growing_memory() -> Result<()> {
        let spool = Spool::new(64_000);
        let mut packets = Vec::new();
        // Three minutes of incoming PCM while the consumer is stalled; no wall-clock sleep.
        for i in 0..180 {
            packets.push(spool.push(vec![i as u8; 32_000])?);
        }
        assert!(spool.memory.load(Ordering::Relaxed) <= 64_000);
        assert!(spool.disk.lock().unwrap().end > 5_000_000);
        for (i, packet) in packets.into_iter().enumerate() {
            assert_eq!(packet.read()?, vec![i as u8; 32_000]);
        }
        assert_eq!(spool.memory.load(Ordering::Relaxed), 0);
        assert_eq!(spool.disk.lock().unwrap().end, 0);
        Ok(())
    }
    #[test]
    fn dropped_batches_release_memory_and_disk_space() -> Result<()> {
        let spool = Spool::new(8);
        let a = spool.push(vec![1; 8])?;
        let b = spool.push(vec![2; 16])?;
        drop(a);
        drop(b);
        assert_eq!(spool.memory.load(Ordering::Relaxed), 0);
        assert_eq!(spool.disk.lock().unwrap().end, 0);
        assert_eq!(spool.push(vec![3; 16])?.read()?, vec![3; 16]);
        Ok(())
    }
}
