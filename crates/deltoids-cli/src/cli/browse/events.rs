//! Input-event draining for the TUI event loop.
//!
//! All input arrives through crossterm's `TerminalEventStream`, the only
//! reader that also delivers the terminal's light/dark reports and color
//! replies. The stream is async; the loop drives it with a waker that
//! unparks the loop's thread, so no executor runs.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use crossterm::event::{Event, TerminalEvent, TerminalEventStream};
use deltoids::ColorMode;
use futures_core::Stream;

use super::color_scheme::SchemeFollower;

/// Wakes the loop's thread when crossterm's reader has an event.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

pub struct TerminalInput {
    /// `None` while a child owns the terminal, and until the next read.
    stream: Option<TerminalEventStream>,
    waker: Waker,
    scheme: SchemeFollower,
}

impl TerminalInput {
    /// Read input on the current thread. With `follow`, also follow the
    /// terminal's light/dark switch.
    pub fn new(follow: bool) -> Self {
        Self {
            stream: None,
            waker: Waker::from(Arc::new(Unpark(thread::current()))),
            scheme: SchemeFollower::new(follow),
        }
    }

    /// Read every input event already buffered into a single batch, blocking
    /// up to `timeout` for the first one. Returns an empty `Vec` on timeout,
    /// and early when the terminal reported a new light/dark mode.
    ///
    /// Draining the whole queue before redrawing keeps a burst of repeated
    /// events collapsed into a single redraw instead of one redraw per event.
    /// Key repeats (holding `j`) and the stream of mouse `Drag` events during a
    /// resize both arrive as bursts; processing one per frame would let motion
    /// continue after the input stops, as the backlog drains one-per-frame.
    pub fn read_burst(&mut self, timeout: Duration) -> Result<Vec<Event>, String> {
        let deadline = Instant::now() + timeout;
        let mut burst = Vec::new();
        loop {
            match self.poll() {
                Poll::Ready(Ok(TerminalEvent::Input(event))) => self.push(&mut burst, event),
                Poll::Ready(Ok(report)) => self.scheme.report(report),
                Poll::Ready(Err(err)) => return Err(err),
                Poll::Pending if self.burst_done(&burst, deadline) => return Ok(burst),
                Poll::Pending => {}
            }
        }
    }

    fn push(&mut self, burst: &mut Vec<Event>, event: Event) {
        if event == Event::FocusGained {
            self.scheme.request_refresh();
        }
        burst.push(event);
    }

    /// Whether the burst ends at a moment with nothing to read; otherwise
    /// wait for the reader's wake or the deadline.
    fn burst_done(&self, burst: &[Event], deadline: Instant) -> bool {
        let now = Instant::now();
        if !burst.is_empty() || self.scheme.has_change() || now >= deadline {
            return true;
        }
        thread::park_timeout(deadline - now);
        false
    }

    fn poll(&mut self) -> Poll<Result<TerminalEvent, String>> {
        let stream = self.stream.get_or_insert_with(TerminalEventStream::default);
        self.scheme.query(stream);
        let mut cx = Context::from_waker(&self.waker);
        match Pin::new(stream).poll_next(&mut cx) {
            Poll::Ready(Some(Ok(event))) => Poll::Ready(Ok(event)),
            Poll::Ready(Some(Err(err))) => {
                Poll::Ready(Err(format!("failed to read input event: {err}")))
            }
            Poll::Ready(None) => Poll::Ready(Err("the input stream ended".to_string())),
            Poll::Pending => Poll::Pending,
        }
    }

    /// The light/dark mode the terminal switched to, once.
    pub fn take_mode_change(&mut self) -> Option<ColorMode> {
        self.scheme.take_change()
    }

    /// Give up the terminal's input before a child runs in the foreground:
    /// turn the light/dark reports off, stop reading, and wait for replies
    /// still in flight, so none reaches the child. The next read takes the
    /// input back and turns the reports on again.
    pub fn handoff(&mut self) {
        self.scheme.disable();
        self.stream = None;
        self.scheme.drain();
    }
}

impl Drop for TerminalInput {
    fn drop(&mut self) {
        self.scheme.disable();
    }
}
