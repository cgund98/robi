//! A side channel for a running command's output.
//!
//! Every mechanism buffers a command's output and returns it when the command
//! exits. A tap gets a copy of each chunk as it is read, so a front end can show
//! the command's progress. It does not change what the command returns: the
//! cap, the truncation flag, and the result are the same with or without one.

use tokio::sync::mpsc;

/// Which pipe a chunk came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// One chunk of raw output, as read from the pipe or the exec stream.
pub type TapChunk = (OutputStream, Vec<u8>);

/// Where a mechanism copies the chunks it reads. Empty by default.
///
/// Unbounded so a slow reader can never hold up the child's pipes. The reader
/// is the shell tool's coalescer, which only appends to a buffer it caps.
#[derive(Debug, Clone, Default)]
pub struct Tap(Option<mpsc::UnboundedSender<TapChunk>>);

impl Tap {
    /// A tap nobody reads. `send` does nothing.
    pub fn none() -> Self {
        Self(None)
    }

    /// A tap and the receiver it feeds. The receiver ends when every clone of the
    /// tap is dropped, which is when the command has finished.
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<TapChunk>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self(Some(tx)), rx)
    }

    pub fn send(&self, stream: OutputStream, bytes: &[u8]) {
        let Some(tx) = &self.0 else {
            return;
        };
        if bytes.is_empty() {
            return;
        }
        // A dropped receiver means nobody is watching any more. The command keeps
        // running and its result is unaffected.
        let _ = tx.send((stream, bytes.to_vec()));
    }
}
