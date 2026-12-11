//! Turns a running command's output into tail snapshots for the live preview.
//!
//! The sandbox tap sends every chunk it reads, which for a chatty command is
//! thousands a second. The coalescer keeps one tail of both streams, in the order
//! the chunks arrived, capped at [`TAIL_LIMIT`]. It sends that whole tail at most
//! once per [`FLUSH_INTERVAL`] when it changed, and again every
//! [`RESEND_INTERVAL`] when it did not. Each snapshot replaces the last, so a
//! listener that missed one, or one that connected mid-command, is whole again
//! on the next.

use std::sync::Arc;
use std::time::Duration;

use robi_core::tool::{OutputTail, ToolReporter};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::agent::sandbox::{OutputStream, Tap, TapChunk};

/// How often a changed tail is sent.
pub const FLUSH_INTERVAL: Duration = Duration::from_millis(100);

/// How often an unchanged tail is sent again while the command runs, so a page
/// that reloaded during a quiet stretch fills in.
pub const RESEND_INTERVAL: Duration = Duration::from_secs(2);

/// The most text one snapshot carries.
pub const TAIL_LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy)]
struct Timing {
    flush: Duration,
    resend: Duration,
    limit: usize,
}

/// A tap whose output reaches `report`, and the task that forwards it.
///
/// Await the handle after the command returns and every clone of the tap is
/// dropped: that is what sends the last snapshot before the call's result is
/// stored.
pub fn start(report: Arc<dyn ToolReporter>) -> (Tap, JoinHandle<()>) {
    start_with(
        report,
        Timing {
            flush: FLUSH_INTERVAL,
            resend: RESEND_INTERVAL,
            limit: TAIL_LIMIT,
        },
    )
}

fn start_with(report: Arc<dyn ToolReporter>, timing: Timing) -> (Tap, JoinHandle<()>) {
    let (tap, rx) = Tap::channel();
    let handle = tokio::spawn(forward(report, rx, timing));
    (tap, handle)
}

async fn forward(
    report: Arc<dyn ToolReporter>,
    mut rx: mpsc::UnboundedReceiver<TapChunk>,
    timing: Timing,
) {
    let mut tail = Tail::new(timing.limit);
    let mut changed = false;
    let mut sent_at = Instant::now();
    let mut ticker = tokio::time::interval(timing.flush);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            chunk = rx.recv() => match chunk {
                Some((stream, bytes)) => {
                    tail.push(stream, &bytes);
                    changed = true;
                }
                None => break,
            },
            _ = ticker.tick() => {
                let resend = sent_at.elapsed() >= timing.resend;
                if (changed || resend) && tail.total_bytes > 0 {
                    report.output(tail.snapshot()).await;
                    changed = false;
                    sent_at = Instant::now();
                }
            }
        }
    }
    if tail.finish() || changed {
        report.output(tail.snapshot()).await;
    }
}

/// The last part of the output, and the bytes held back per stream.
struct Tail {
    text: String,
    /// Bytes of output decoded so far, kept or cut.
    total_bytes: u64,
    cut: bool,
    limit: usize,
    /// The start of a character whose other bytes have not arrived, per stream.
    stdout_carry: Vec<u8>,
    stderr_carry: Vec<u8>,
}

impl Tail {
    fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            total_bytes: 0,
            cut: false,
            limit,
            stdout_carry: Vec::new(),
            stderr_carry: Vec::new(),
        }
    }

    fn snapshot(&self) -> OutputTail {
        OutputTail {
            text: self.text.clone(),
            total_bytes: self.total_bytes,
            cut: self.cut,
        }
    }

    fn push(&mut self, stream: OutputStream, bytes: &[u8]) {
        let carry = match stream {
            OutputStream::Stdout => &mut self.stdout_carry,
            OutputStream::Stderr => &mut self.stderr_carry,
        };
        carry.extend_from_slice(bytes);
        let (text, held) = decode(carry);
        let held = held.len();
        // Keep only the incomplete character for the next read.
        carry.drain(..carry.len() - held);
        self.append(&text);
    }

    /// Sends what is held back, lossily. Whether that changed the tail.
    fn finish(&mut self) -> bool {
        let mut held = String::new();
        for carry in [&mut self.stdout_carry, &mut self.stderr_carry] {
            if !carry.is_empty() {
                held.push_str(&String::from_utf8_lossy(carry));
                carry.clear();
            }
        }
        let changed = !held.is_empty();
        self.append(&held);
        changed
    }

    fn append(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.total_bytes += text.len() as u64;
        self.text.push_str(text);
        if self.text.len() <= self.limit {
            return;
        }
        let mut cut = self.text.len() - self.limit;
        while !self.text.is_char_boundary(cut) {
            cut += 1;
        }
        // Start at a line when one begins in the kept text, so the preview does
        // not open on half a line.
        if let Some(newline) = self.text[cut..].find('\n') {
            if newline + 1 < self.text.len() - cut {
                cut += newline + 1;
            }
        }
        self.text.drain(..cut);
        self.cut = true;
    }
}

/// The text in `bytes`, and an incomplete character at the end to hold back.
/// Bytes that can never be valid become U+FFFD.
fn decode(bytes: &[u8]) -> (String, &[u8]) {
    let mut text = String::new();
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                text.push_str(valid);
                return (text, &[]);
            }
            Err(err) => {
                let (valid, after) = rest.split_at(err.valid_up_to());
                // `valid_up_to` marks valid UTF-8, so this cannot fail.
                text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                match err.error_len() {
                    Some(len) => {
                        text.push(char::REPLACEMENT_CHARACTER);
                        rest = &after[len..];
                    }
                    None => return (text, after),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use robi_core::message::SubagentSnapshot;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorded(Mutex<Vec<OutputTail>>);

    #[async_trait]
    impl ToolReporter for Recorded {
        async fn subagent(&self, _snapshot: SubagentSnapshot) {}

        fn wants_output(&self) -> bool {
            true
        }

        async fn output(&self, tail: OutputTail) {
            self.0.lock().unwrap().push(tail);
        }
    }

    fn timing(flush_ms: u64, resend_ms: u64) -> Timing {
        Timing {
            flush: Duration::from_millis(flush_ms),
            resend: Duration::from_millis(resend_ms),
            limit: 1024,
        }
    }

    #[test]
    fn both_streams_share_one_tail_in_arrival_order() {
        let mut tail = Tail::new(1024);
        tail.push(OutputStream::Stdout, b"one\n");
        tail.push(OutputStream::Stderr, b"warn\n");
        tail.push(OutputStream::Stdout, b"two\n");
        assert_eq!(tail.text, "one\nwarn\ntwo\n");
        assert_eq!(tail.total_bytes, 13);
        assert!(!tail.cut);
    }

    #[test]
    fn a_split_character_waits_for_its_other_bytes() {
        let mut tail = Tail::new(1024);
        let snowman = "☃".as_bytes();
        tail.push(OutputStream::Stdout, b"a");
        tail.push(OutputStream::Stdout, &snowman[..1]);
        // Another stream's text is not held up by it.
        tail.push(OutputStream::Stderr, b"!");
        assert_eq!(tail.text, "a!");
        tail.push(OutputStream::Stdout, &snowman[1..]);
        assert_eq!(tail.text, "a!☃");
    }

    #[test]
    fn invalid_bytes_become_replacement_characters() {
        let mut tail = Tail::new(1024);
        tail.push(OutputStream::Stdout, &[b'a', 0xff, b'b']);
        assert_eq!(tail.text, "a\u{FFFD}b");
    }

    #[test]
    fn past_the_limit_the_front_is_cut_at_a_line() {
        let mut tail = Tail::new(10);
        tail.push(OutputStream::Stdout, b"aaaa\nbbbb\ncccc\n");
        assert_eq!(tail.text, "cccc\n");
        assert!(tail.cut);
        assert_eq!(tail.total_bytes, 15);
    }

    #[test]
    fn a_long_line_is_cut_at_a_character_boundary() {
        let mut tail = Tail::new(4);
        tail.push(OutputStream::Stdout, "ab☃cd".as_bytes());
        assert_eq!(tail.text, "cd");
        assert!(tail.cut);
    }

    #[test]
    fn finishing_sends_a_held_back_character_lossily() {
        let mut tail = Tail::new(1024);
        tail.push(OutputStream::Stdout, &"☃".as_bytes()[..2]);
        assert_eq!(tail.text, "");
        assert!(tail.finish());
        assert_eq!(tail.text, "\u{FFFD}");
    }

    #[tokio::test]
    async fn the_last_snapshot_holds_everything_when_the_tap_closes() {
        let report = Arc::new(Recorded::default());
        let (tap, handle) = start_with(report.clone(), timing(3_600_000, 3_600_000));
        tap.send(OutputStream::Stdout, b"one\n");
        tap.send(OutputStream::Stderr, b"oops\n");
        tap.send(OutputStream::Stdout, b"two\n");
        drop(tap);
        handle.await.unwrap();

        let tails = report.0.lock().unwrap().clone();
        let last = tails.last().expect("a snapshot");
        assert_eq!(last.text, "one\noops\ntwo\n");
        assert_eq!(last.total_bytes, 13);
        assert!(tails.len() <= 2, "batched, not one per send: {tails:?}");
    }

    #[tokio::test]
    async fn a_changed_tail_is_sent_while_the_command_runs() {
        let report = Arc::new(Recorded::default());
        let (tap, handle) = start_with(report.clone(), timing(10, 3_600_000));
        tap.send(OutputStream::Stdout, b"progress\n");
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            report.0.lock().unwrap().len(),
            1,
            "sent before the end, once"
        );
        drop(tap);
        handle.await.unwrap();
    }

    #[tokio::test]
    async fn an_unchanged_tail_is_sent_again_after_the_resend_interval() {
        let report = Arc::new(Recorded::default());
        let (tap, handle) = start_with(report.clone(), timing(5, 30));
        tap.send(OutputStream::Stdout, b"quiet now\n");
        tokio::time::sleep(Duration::from_millis(150)).await;
        let tails = report.0.lock().unwrap().clone();
        assert!(tails.len() >= 3, "resent while quiet: {}", tails.len());
        assert!(tails.iter().all(|tail| tail.text == "quiet now\n"));
        drop(tap);
        handle.await.unwrap();
    }
}
