//! The job trace: masking, size cap, sections and the offset bookkeeping for
//! incremental uploads (`PATCH /runner/jobs/:id/trace`, CI_SPEC.md §5).

use crate::mask::{MaskSet, MaskStream};
use std::sync::{Arc, Mutex, MutexGuard};

/// Default trace limit (SECURITY.md §7: 16 MB).
pub const DEFAULT_TRACE_LIMIT: u64 = 16 * 1024 * 1024;

/// Largest chunk sent in one `PATCH` request.
pub const MAX_PATCH_CHUNK: usize = 1024 * 1024;

/// Shared, cloneable handle used by executors to write job output.
#[derive(Clone)]
pub struct Trace {
    inner: Arc<Mutex<TraceState>>,
}

struct TraceState {
    mask: MaskStream,
    buffer: TraceBuffer,
    limit: u64,
    accepted: u64,
    truncated: bool,
    finished: bool,
}

impl Trace {
    pub fn new(masks: &MaskSet, limit: u64) -> Trace {
        Trace {
            inner: Arc::new(Mutex::new(TraceState {
                mask: masks.stream(),
                buffer: TraceBuffer::default(),
                limit,
                accepted: 0,
                truncated: false,
                finished: false,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, TraceState> {
        // A poisoned lock only means a writer panicked mid-append; the buffer
        // is still consistent enough to keep going.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Appends raw job output. Masked values never reach the buffer.
    pub fn write(&self, data: &[u8]) {
        let mut st = self.lock();
        if st.finished || st.truncated {
            return;
        }
        let redacted = st.mask.push(data);
        st.append(&redacted);
    }

    pub fn write_str(&self, s: &str) {
        self.write(s.as_bytes());
    }

    /// Writes a runner message on its own line.
    pub fn line(&self, s: &str) {
        let mut text = String::with_capacity(s.len() + 1);
        text.push_str(s);
        text.push('\n');
        self.write(text.as_bytes());
    }

    /// Writes a bold green informational line, like GitLab's runner.
    pub fn info(&self, s: &str) {
        self.line(&format!("\x1b[32;1m{s}\x1b[0;m"));
    }

    /// Writes a bold yellow warning line.
    pub fn warn(&self, s: &str) {
        self.line(&format!("\x1b[0;33mWARNING: {s}\x1b[0;m"));
    }

    /// Writes a bold red error line.
    pub fn error(&self, s: &str) {
        self.line(&format!("\x1b[31;1mERROR: {s}\x1b[0;m"));
    }

    /// Opens a collapsible section (GitLab format).
    pub fn section_start(&self, name: &str, header: &str) {
        self.write_str(&section_start(now(), name, header, false));
    }

    pub fn section_end(&self, name: &str) {
        self.write_str(&section_end(now(), name));
    }

    /// Releases the bytes the masker held back. Nothing can be written after.
    pub fn finish(&self) {
        let mut st = self.lock();
        if st.finished {
            return;
        }
        let rest = st.mask.finish();
        st.append(&rest);
        st.finished = true;
    }

    pub fn is_finished(&self) -> bool {
        self.lock().finished
    }

    /// Next chunk to upload: `(start offset, bytes)`.
    pub fn pending(&self, max: usize) -> Option<(u64, Vec<u8>)> {
        self.lock().buffer.pending(max)
    }

    /// The server acknowledged everything up to `offset` (exclusive).
    pub fn ack(&self, offset: u64) -> Result<(), TraceGap> {
        self.lock().buffer.ack(offset)
    }

    /// Total bytes in the trace (after masking and truncation).
    pub fn len(&self) -> u64 {
        self.lock().buffer.total()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes not yet acknowledged by the server.
    pub fn unacknowledged(&self) -> usize {
        self.lock().buffer.data.len()
    }

    /// CRC32 over every byte of the trace.
    pub fn crc32(&self) -> u32 {
        self.lock().buffer.crc.clone().finalize()
    }
}

impl TraceState {
    fn append(&mut self, data: &[u8]) {
        if data.is_empty() || self.truncated {
            return;
        }
        let room = self.limit.saturating_sub(self.accepted);
        if (data.len() as u64) <= room {
            self.accepted += data.len() as u64;
            self.buffer.push(data);
            return;
        }
        let take = usize::try_from(room).unwrap_or(usize::MAX).min(data.len());
        self.buffer.push(&data[..take]);
        self.accepted += take as u64;
        self.truncated = true;
        let msg = format!(
            "\n\x1b[31;1mJob's log exceeded limit of {} bytes.\nJob execution will continue but no more output will be collected.\x1b[0;m\n",
            self.limit
        );
        // The notice itself is allowed past the limit.
        self.buffer.push(msg.as_bytes());
    }
}

/// Unacknowledged trace bytes and their absolute position.
///
/// `base` is the offset of `data[0]`: everything before it was acknowledged by
/// the server and dropped, so memory is bounded by the trace limit.
#[derive(Default)]
pub struct TraceBuffer {
    base: u64,
    data: Vec<u8>,
    crc: crc32fast::Hasher,
}

/// The server asked for bytes the runner already dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("server trace offset {requested} is before the retained offset {retained}")]
pub struct TraceGap {
    pub requested: u64,
    pub retained: u64,
}

impl TraceBuffer {
    pub fn push(&mut self, data: &[u8]) {
        self.crc.update(data);
        self.data.extend_from_slice(data);
    }

    pub fn total(&self) -> u64 {
        self.base + self.data.len() as u64
    }

    pub fn base(&self) -> u64 {
        self.base
    }

    pub fn pending(&self, max: usize) -> Option<(u64, Vec<u8>)> {
        if self.data.is_empty() {
            return None;
        }
        let n = self.data.len().min(max.max(1));
        Some((self.base, self.data[..n].to_vec()))
    }

    /// Moves the acknowledged offset. Offsets past the end are clamped; an
    /// offset before `base` cannot be served any more and is an error.
    pub fn ack(&mut self, offset: u64) -> Result<(), TraceGap> {
        if offset < self.base {
            return Err(TraceGap {
                requested: offset,
                retained: self.base,
            });
        }
        let drop = usize::try_from(offset - self.base)
            .unwrap_or(usize::MAX)
            .min(self.data.len());
        self.data.drain(..drop);
        self.base += drop as u64;
        Ok(())
    }
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// `\e[0Ksection_start:<ts>:<name>[collapsed=true]\r\e[0K<header>` (CI_SPEC §5).
pub fn section_start(ts: i64, name: &str, header: &str, collapsed: bool) -> String {
    let opts = if collapsed { "[collapsed=true]" } else { "" };
    format!("\x1b[0Ksection_start:{ts}:{name}{opts}\r\x1b[0K\x1b[36;1m{header}\x1b[0;m\n")
}

pub fn section_end(ts: i64, name: &str) -> String {
    format!("\x1b[0Ksection_end:{ts}:{name}\r\x1b[0K")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(t: &Trace) -> Vec<u8> {
        let mut all = Vec::new();
        while let Some((start, chunk)) = t.pending(7) {
            assert_eq!(start as usize, all.len());
            all.extend_from_slice(&chunk);
            t.ack(start + chunk.len() as u64).unwrap();
        }
        all
    }

    #[test]
    fn masks_before_buffering() {
        let masks = MaskSet::new(["hunter2hunter2"]);
        let t = Trace::new(&masks, DEFAULT_TRACE_LIMIT);
        t.write(b"pw=hunter2h");
        t.write(b"unter2 ok\n");
        t.finish();
        assert_eq!(drain(&t), b"pw=[MASKED] ok\n");
    }

    #[test]
    fn crc_matches_whole_trace() {
        let t = Trace::new(&MaskSet::new([]), DEFAULT_TRACE_LIMIT);
        t.write(b"hello ");
        t.write(b"world");
        t.finish();
        let all = drain(&t);
        assert_eq!(t.crc32(), crc32fast::hash(&all));
        assert_eq!(t.len(), 11);
        assert_eq!(t.unacknowledged(), 0);
    }

    #[test]
    fn truncates_at_the_limit_with_a_notice() {
        let t = Trace::new(&MaskSet::new([]), 10);
        t.write(b"0123456789abcdef");
        t.write(b"more");
        t.finish();
        let all = String::from_utf8(drain(&t)).unwrap();
        assert!(all.starts_with("0123456789\n"));
        assert!(all.contains("Job's log exceeded limit of 10 bytes."));
        // Only the notice itself says "more"; the dropped output is gone.
        assert_eq!(all.matches("more").count(), 1);
        assert!(!all.contains("abcdef"));
    }

    #[test]
    fn offset_state_machine() {
        let mut b = TraceBuffer::default();
        b.push(b"abcdef");
        assert_eq!(b.pending(4), Some((0, b"abcd".to_vec())));
        // Partial acknowledgement (server stored fewer bytes).
        b.ack(2).unwrap();
        assert_eq!(b.pending(100), Some((2, b"cdef".to_vec())));
        // Re-acknowledging an earlier, still retained offset is fine.
        b.ack(2).unwrap();
        // Server asks to resend from an offset that was dropped.
        assert_eq!(
            b.ack(1),
            Err(TraceGap {
                requested: 1,
                retained: 2
            })
        );
        // Past the end is clamped.
        b.ack(100).unwrap();
        assert_eq!(b.total(), 6);
        assert_eq!(b.pending(10), None);
        b.push(b"g");
        assert_eq!(b.pending(10), Some((6, b"g".to_vec())));
    }

    #[test]
    fn writes_after_finish_are_ignored() {
        let t = Trace::new(&MaskSet::new([]), DEFAULT_TRACE_LIMIT);
        t.write(b"a");
        t.finish();
        t.write(b"b");
        assert_eq!(drain(&t), b"a");
        assert!(t.is_finished());
    }

    #[test]
    fn section_format() {
        assert_eq!(
            section_start(1700000000, "step_script", "Executing", false),
            "\x1b[0Ksection_start:1700000000:step_script\r\x1b[0K\x1b[36;1mExecuting\x1b[0;m\n"
        );
        assert!(section_start(1, "x", "h", true).contains("section_start:1:x[collapsed=true]\r"));
        assert_eq!(
            section_end(1700000001, "step_script"),
            "\x1b[0Ksection_end:1700000001:step_script\r\x1b[0K"
        );
    }
}
