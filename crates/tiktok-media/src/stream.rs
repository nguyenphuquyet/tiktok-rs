//! Sparse, append-only media buffer shared between the network streamer and
//! the decode workers.
//!
//! Chunks can arrive at any offset (initial prefix, tail `moov`, seek jump) and
//! are merged into sorted contiguous segments. Readers never copy the whole
//! file: a sample is only available once every byte it needs has arrived.

use std::sync::Mutex;

use crate::MediaError;
use crate::mp4::{MAX_MEDIA_BYTES, Sample};

#[derive(Debug, Clone)]
struct Segment {
    start: u64,
    data: Vec<u8>,
}

impl Segment {
    fn end(&self) -> u64 {
        self.start.saturating_add(self.data.len() as u64)
    }
}

#[derive(Debug)]
struct BufferState {
    segments: Vec<Segment>,
    total_len: Option<u64>,
    failed: Option<String>,
}

/// Thread-safe sparse byte store bounded by [`MAX_MEDIA_BYTES`].
#[derive(Debug)]
pub struct MediaBuffer {
    state: Mutex<BufferState>,
}

impl MediaBuffer {
    pub fn new(total_len: Option<u64>) -> Self {
        Self {
            state: Mutex::new(BufferState {
                segments: Vec::new(),
                total_len: total_len.filter(|&total| total <= MAX_MEDIA_BYTES as u64),
                failed: None,
            }),
        }
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let total = bytes.len() as u64;
        let buffer = Self::new(Some(total));
        if !bytes.is_empty()
            && let Err(error) = buffer.append(0, &bytes)
        {
            buffer.fail(error.to_string());
        }
        buffer
    }

    pub fn total_len(&self) -> Option<u64> {
        self.lock().total_len
    }

    /// Set the known file length. A conflicting length is rejected so a
    /// misbehaving range response cannot shrink or grow the accepted file.
    pub fn set_total_len(&self, total_len: u64) -> Result<(), MediaError> {
        if total_len > MAX_MEDIA_BYTES as u64 {
            return Err(MediaError::Unsupported("media larger than in-memory cap"));
        }
        let mut state = self.lock();
        match state.total_len {
            None => {
                state.total_len = Some(total_len);
                Ok(())
            }
            Some(existing) if existing == total_len => Ok(()),
            Some(_) => Err(MediaError::Malformed("conflicting media length")),
        }
    }

    pub fn append(&self, offset: u64, data: &[u8]) -> Result<(), MediaError> {
        if data.is_empty() {
            return Ok(());
        }
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or(MediaError::Malformed("media append overflow"))?;
        let mut state = self.lock();
        if let Some(message) = &state.failed {
            return Err(MediaError::Io(message.clone()));
        }
        if end > MAX_MEDIA_BYTES as u64 {
            return Err(MediaError::Unsupported("media larger than in-memory cap"));
        }
        if let Some(total) = state.total_len
            && end > total
        {
            return Err(MediaError::Malformed("media append past end of file"));
        }

        // Sequential append fast path: extend the last segment in place.
        if let Some(last) = state.segments.last_mut()
            && last.end() == offset
        {
            last.data.extend_from_slice(data);
            return Ok(());
        }

        // Find the first segment that touches or overlaps the new range.
        let mut index = state
            .segments
            .partition_point(|segment| segment.end() < offset);
        if index >= state.segments.len() || state.segments[index].start > end {
            // Disjoint: insert in sorted order.
            state.segments.insert(
                index,
                Segment {
                    start: offset,
                    data: data.to_vec(),
                },
            );
            return Ok(());
        }

        let mut merge_start = offset;
        let mut merge_end = end;
        let first = index;
        while index < state.segments.len() && state.segments[index].start <= merge_end {
            merge_start = merge_start.min(state.segments[index].start);
            merge_end = merge_end.max(state.segments[index].end());
            index += 1;
        }
        let merged_len = usize::try_from(merge_end - merge_start)
            .map_err(|_| MediaError::Malformed("media append overflow"))?;
        if merged_len > MAX_MEDIA_BYTES {
            return Err(MediaError::Unsupported("media larger than in-memory cap"));
        }
        let mut merged = vec![0_u8; merged_len];
        for segment in &state.segments[first..index] {
            let dst = (segment.start - merge_start) as usize;
            merged[dst..dst + segment.data.len()].copy_from_slice(&segment.data);
        }
        let dst = (offset - merge_start) as usize;
        merged[dst..dst + data.len()].copy_from_slice(data);
        state.segments.splice(
            first..index,
            [Segment {
                start: merge_start,
                data: merged,
            }],
        );
        Ok(())
    }

    /// Read `len` bytes at `offset`. `Ok(None)` means the bytes have not
    /// arrived yet; `Err` means the buffer failed or the request is invalid.
    pub fn read(&self, offset: u64, len: usize) -> Result<Option<Vec<u8>>, MediaError> {
        let state = self.lock();
        if let Some(message) = &state.failed {
            return Err(MediaError::Io(message.clone()));
        }
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        let end = offset
            .checked_add(len as u64)
            .ok_or(MediaError::Malformed("media read overflow"))?;
        if let Some(total) = state.total_len
            && end > total
        {
            return Err(MediaError::Malformed("media read past end of file"));
        }
        let index = state
            .segments
            .partition_point(|segment| segment.end() <= offset);
        let Some(segment) = state.segments.get(index) else {
            return Ok(None);
        };
        if segment.start > offset || segment.end() < end {
            return Ok(None);
        }
        let start = (offset - segment.start) as usize;
        let stop = start + len;
        Ok(Some(segment.data[start..stop].to_vec()))
    }

    pub fn covers(&self, offset: u64, len: usize) -> Result<bool, MediaError> {
        if len == 0 {
            return Ok(true);
        }
        Ok(self.read(offset, len)?.is_some())
    }

    /// End of the contiguous coverage that contains `offset`, or `offset`
    /// itself when the byte at `offset` is not buffered.
    pub fn contiguous_end_from(&self, offset: u64) -> u64 {
        let state = self.lock();
        let index = state
            .segments
            .partition_point(|segment| segment.end() <= offset);
        match state.segments.get(index) {
            Some(segment) if segment.start <= offset && offset < segment.end() => segment.end(),
            _ => offset,
        }
    }

    /// Sorted non-overlapping ranges, cloned for metadata parsing.
    pub fn ranges(&self) -> Vec<(u64, Vec<u8>)> {
        let state = self.lock();
        state
            .segments
            .iter()
            .map(|segment| (segment.start, segment.data.clone()))
            .collect()
    }

    /// Complete file bytes only when one contiguous segment covers `0..total`.
    pub fn full_bytes(&self) -> Option<Vec<u8>> {
        let state = self.lock();
        let total = state.total_len?;
        if state.segments.len() != 1 {
            return None;
        }
        let segment = &state.segments[0];
        if segment.start == 0 && segment.data.len() as u64 == total {
            Some(segment.data.clone())
        } else {
            None
        }
    }

    pub fn is_complete(&self) -> bool {
        self.full_bytes().is_some()
    }

    /// Total buffered bytes across all segments.
    pub fn len(&self) -> usize {
        self.lock()
            .segments
            .iter()
            .map(|segment| segment.data.len())
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Mark the buffer failed; subsequent reads report the error so decode
    /// workers stop instead of waiting forever for missing bytes.
    pub fn fail(&self, message: impl Into<String>) {
        let mut state = self.lock();
        if state.failed.is_none() {
            state.failed = Some(message.into());
        }
    }

    pub fn failed(&self) -> Option<String> {
        self.lock().failed.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BufferState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Read one sample from a shared buffer without knowing the whole file.
pub fn read_sample(buffer: &MediaBuffer, sample: &Sample) -> Result<Option<Vec<u8>>, MediaError> {
    let len =
        usize::try_from(sample.size).map_err(|_| MediaError::Malformed("sample too large"))?;
    buffer.read(sample.offset, len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_buffer_merges_overlapping_and_adjacent_appends() {
        let buffer = MediaBuffer::new(Some(10));
        buffer.append(4, b"ef").expect("tail");
        buffer.append(0, b"ab").expect("head");
        assert_eq!(buffer.read(0, 2).expect("read"), Some(b"ab".to_vec()));
        assert_eq!(buffer.read(2, 2).expect("read"), None);
        assert_eq!(buffer.read(5, 2).expect("read"), None);
        assert!(!buffer.covers(0, 6).expect("covers"));
        assert_eq!(buffer.contiguous_end_from(0), 2);

        buffer.append(2, b"cd").expect("bridge");
        assert_eq!(buffer.read(0, 6).expect("read"), Some(b"abcdef".to_vec()));
        assert_eq!(buffer.contiguous_end_from(0), 6);
        assert!(!buffer.is_complete());
        assert_eq!(buffer.len(), 6);

        // Overlapping writes keep the file bounded and contiguous.
        buffer.append(3, b"XY").expect("overlap");
        assert_eq!(buffer.read(0, 6).expect("read"), Some(b"abcXYf".to_vec()));
        assert!(buffer.append(0, b"0123456789A").is_err());
        buffer.append(6, b"ghij").expect("finish");
        assert!(buffer.is_complete());
        assert_eq!(buffer.full_bytes().expect("full"), b"abcXYfghij".to_vec());
    }

    #[test]
    fn sparse_buffer_tracks_single_total_length_and_failure() {
        let buffer = MediaBuffer::new(None);
        buffer.set_total_len(4).expect("total");
        buffer.set_total_len(4).expect("same total");
        assert!(buffer.set_total_len(5).is_err());
        assert!(buffer.append(0, b"toolong").is_err());
        assert!(buffer.read(2, 3).is_err());
        buffer.append(0, b"ab").expect("prefix");
        assert!(!buffer.covers(1, 2).expect("covers"));
        assert!(buffer.covers(0, 2).expect("covers"));

        buffer.fail("socket closed");
        assert_eq!(buffer.failed().as_deref(), Some("socket closed"));
        assert!(buffer.read(0, 1).is_err());
        assert!(buffer.append(2, b"cd").is_err());
    }
}
