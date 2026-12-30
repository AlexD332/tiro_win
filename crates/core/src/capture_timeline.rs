//! Keeping a captured Track on the clock. Segment times are counted from the audio read, but Windows' loopback
//! capture delivers nothing while nothing plays, and a device can vanish mid-Meeting: the missing stretch has to
//! be filled with silence, or everything after it lands early.

use std::io::{self, Read};
use std::sync::mpsc::Receiver;
use std::time::Duration;

/// How far a Track may fall behind the clock before it is filled. Above the jitter of capture packets.
const LATE: Duration = Duration::from_millis(200);
/// How far behind the clock filling leaves it, for audio already on its way.
const IN_FLIGHT: Duration = Duration::from_millis(50);

/// Counts a Track's samples against the time since it started.
pub struct Timeline {
    rate: u32,
    samples: u64,
}

impl Timeline {
    pub fn new(rate: u32) -> Self {
        Self { rate, samples: 0 }
    }

    /// `samples` of audio were captured.
    pub fn captured(&mut self, samples: usize) {
        self.samples += samples as u64;
    }

    /// The samples of silence to add, `elapsed` after the start, when no captured audio is waiting. Counted as
    /// delivered.
    pub fn silence_owed(&mut self, elapsed: Duration) -> usize {
        let at = |time: Duration| (time.as_secs_f64() * f64::from(self.rate)) as u64;
        if at(elapsed.saturating_sub(LATE)) <= self.samples {
            return 0;
        }
        let owed = at(elapsed.saturating_sub(IN_FLIGHT)) - self.samples;
        self.samples += owed;
        owed as usize
    }
}

/// Reads the chunks of audio sent down a channel; ends once the sender is gone and all of them have been read.
pub struct ChannelReader {
    chunks: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    read: usize,
}

impl ChannelReader {
    pub fn new(chunks: Receiver<Vec<u8>>) -> Self {
        Self { chunks, chunk: Vec::new(), read: 0 }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        while self.read == self.chunk.len() {
            let Ok(chunk) = self.chunks.recv() else { return Ok(0) };
            (self.chunk, self.read) = (chunk, 0);
        }
        let n = buffer.len().min(self.chunk.len() - self.read);
        buffer[..n].copy_from_slice(&self.chunk[self.read..self.read + n]);
        self.read += n;
        Ok(n)
    }
}
