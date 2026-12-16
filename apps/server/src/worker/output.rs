//! A job's combined stdout/stderr, kept in memory up to the job's output
//! limit.
//!
//! Offsets count bytes across both streams in arrival order and never go
//! back, so a runtime that reads by offset after a reconnect sees exactly what
//! it missed. When the job writes more than its limit, the oldest bytes are
//! dropped and `truncated_before` says where retained output starts.

use std::collections::VecDeque;

use vibex_core::{ComputeOutputChunk, ComputeOutputStream};

/// Consecutive writes to one stream are merged into segments of at most this
/// many bytes.
const SEGMENT_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub struct OutputLog {
    limit: u64,
    /// `(stream, offset of the first byte, bytes)`, oldest first.
    segments: VecDeque<(ComputeOutputStream, u64, Vec<u8>)>,
    /// Offset of the first retained byte.
    start: u64,
    /// Offset one past the last byte ever written.
    end: u64,
}

impl OutputLog {
    pub fn new(limit: u64) -> Self {
        Self {
            limit: limit.max(1),
            segments: VecDeque::new(),
            start: 0,
            end: 0,
        }
    }

    pub fn total_bytes(&self) -> u64 {
        self.end
    }

    pub fn truncated_before(&self) -> u64 {
        self.start
    }

    pub fn push(&mut self, stream: ComputeOutputStream, mut bytes: &[u8]) {
        // Only the most recent `limit` bytes can ever be kept.
        let limit = usize::try_from(self.limit).unwrap_or(usize::MAX);
        if bytes.len() > limit {
            let skipped = bytes.len() - limit;
            self.end += skipped as u64;
            self.start = self.end;
            self.segments.clear();
            bytes = &bytes[skipped..];
        }
        while !bytes.is_empty() {
            let merge = self
                .segments
                .back()
                .is_some_and(|(last, _, data)| *last == stream && data.len() < SEGMENT_BYTES);
            if !merge {
                self.segments.push_back((stream, self.end, Vec::new()));
            }
            let Some((_, _, data)) = self.segments.back_mut() else {
                break;
            };
            let take = (SEGMENT_BYTES - data.len()).min(bytes.len());
            data.extend_from_slice(&bytes[..take]);
            self.end += take as u64;
            bytes = &bytes[take..];
        }
        self.trim();
    }

    fn trim(&mut self) {
        while self.end - self.start > self.limit {
            let excess = self.end - self.start - self.limit;
            let Some((_, offset, data)) = self.segments.front_mut() else {
                break;
            };
            if (data.len() as u64) <= excess {
                self.start += data.len() as u64;
                self.segments.pop_front();
            } else {
                let cut = usize::try_from(excess).unwrap_or(data.len());
                data.drain(..cut);
                *offset += excess;
                self.start += excess;
            }
        }
    }

    /// Output after `after` (clamped to what is retained), at most `max`
    /// bytes. While the job may still write (`open`), a trailing incomplete
    /// UTF-8 sequence is held back for the next read instead of being
    /// replaced. Returns the chunks and the offset to read from next.
    pub fn read(&self, after: u64, max: usize, open: bool) -> (Vec<ComputeOutputChunk>, u64) {
        let mut position = after.max(self.start).min(self.end);
        let mut budget = max;
        let mut chunks = Vec::new();
        for (stream, offset, data) in &self.segments {
            let segment_end = offset + data.len() as u64;
            if budget == 0 {
                break;
            }
            if segment_end <= position {
                continue;
            }
            let from = usize::try_from(position - offset).unwrap_or(0);
            let to = (from + budget).min(data.len());
            let mut slice = &data[from..to];
            let is_tail = to == data.len() && segment_end == self.end;
            if (open && is_tail) || to < data.len() {
                // Hold back a character cut in half by the budget or still
                // being written.
                if let Err(error) = std::str::from_utf8(slice)
                    && error.error_len().is_none()
                {
                    slice = &slice[..error.valid_up_to()];
                }
            }
            if slice.is_empty() {
                break;
            }
            chunks.push(ComputeOutputChunk {
                stream: *stream,
                offset: position,
                len: slice.len() as u64,
                text: String::from_utf8_lossy(slice).into_owned(),
            });
            position += slice.len() as u64;
            budget -= slice.len();
            if position < segment_end {
                break;
            }
        }
        (chunks, position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(chunks: &[ComputeOutputChunk]) -> String {
        chunks.iter().map(|chunk| chunk.text.as_str()).collect()
    }

    #[test]
    fn reads_page_by_offset_and_keep_streams_apart() {
        let mut log = OutputLog::new(1024);
        log.push(ComputeOutputStream::Stdout, b"hello ");
        log.push(ComputeOutputStream::Stderr, b"oops ");
        log.push(ComputeOutputStream::Stdout, b"world");
        let (chunks, next) = log.read(0, 1024, false);
        assert_eq!(next, 16);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[1].stream, ComputeOutputStream::Stderr);
        assert_eq!(chunks[1].offset, 6);
        assert_eq!(text(&chunks), "hello oops world");
        let (page, next) = log.read(3, 5, false);
        assert_eq!(text(&page), "lo oo");
        assert_eq!(next, 8);
        assert!(log.read(16, 10, false).0.is_empty());
    }

    #[test]
    fn the_limit_keeps_the_most_recent_bytes() {
        let mut log = OutputLog::new(10);
        log.push(ComputeOutputStream::Stdout, b"0123456789");
        log.push(ComputeOutputStream::Stdout, b"abcde");
        assert_eq!(log.total_bytes(), 15);
        assert_eq!(log.truncated_before(), 5);
        let (chunks, next) = log.read(0, 100, false);
        assert_eq!(text(&chunks), "56789abcde");
        assert_eq!(chunks[0].offset, 5);
        assert_eq!(next, 15);
        // One write larger than the limit keeps only its tail.
        log.push(ComputeOutputStream::Stderr, &[b'z'; 25]);
        assert_eq!(log.truncated_before(), 30);
        assert_eq!(log.read(0, 100, false).0[0].len, 10);
    }

    #[test]
    fn a_split_character_waits_for_the_next_read_while_the_job_runs() {
        let mut log = OutputLog::new(1024);
        let euro = "€".as_bytes();
        log.push(ComputeOutputStream::Stdout, b"a");
        log.push(ComputeOutputStream::Stdout, &euro[..2]);
        let (chunks, next) = log.read(0, 100, true);
        assert_eq!(text(&chunks), "a");
        assert_eq!(next, 1);
        log.push(ComputeOutputStream::Stdout, &euro[2..]);
        let (chunks, next) = log.read(next, 100, true);
        assert_eq!(text(&chunks), "€");
        assert_eq!(next, 4);
    }
}
