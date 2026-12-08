//! Follow the terminal's light/dark switch (DEC mode 2031).
//!
//! Adapted from codex's `PaletteSource` (openai/codex
//! `codex-rs/tui/src/tui/palette_source.rs`). The TUI enables 2031 only
//! when the terminal reports it as reset, so it never takes the mode from
//! another program. On a change report or on focus regain it reads the
//! terminal's default colors (OSC 10/11) and decides the mode from them.
//! Every query batch ends with a 2031 status request and a DA1 request.
//! The status reply marks the end of the batch's color replies. The DA1
//! reply, which practically every terminal sends, ends the input reader's
//! hold on Escape.

use std::io::{self, Write};
use std::time::Duration;

use crossterm::event::{ColorReportHandoff, TerminalEvent, TerminalEventStream};
use crossterm::style::Color;
use deltoids::ColorMode;

const STATUS: &[u8] = b"\x1b[?2031$p";
const DA1: &[u8] = b"\x1b[c";
const ENABLE: &[u8] = b"\x1b[?2031h";
const DISABLE: &[u8] = b"\x1b[?2031l";
const COLOR_QUERY: &[u8] = b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\";
/// How long a handoff waits for outstanding replies before the child runs.
const HANDOFF_TIMEOUT: Duration = Duration::from_secs(2);

fn send(parts: &[&[u8]]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    for bytes in parts {
        out.write_all(bytes)?;
    }
    out.flush()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// `mode` is explicit in the config: no queries.
    Off,
    /// Ask whether 2031 is free to take.
    Probe,
    /// Wait for the reply to the probe.
    AwaitReset,
    /// 2031 is free: enable it and read the colors.
    Enable,
    /// 2031 is on. Record color replies until the batch's status reply.
    Listening,
    /// Read the colors again.
    Refresh,
}

pub(super) struct SchemeFollower {
    phase: Phase,
    foreground: Option<(u8, u8, u8)>,
    background: Option<(u8, u8, u8)>,
    handoff: ColorReportHandoff,
    change: Option<ColorMode>,
}

impl SchemeFollower {
    pub(super) fn new(follow: bool) -> Self {
        Self {
            phase: if follow { Phase::Probe } else { Phase::Off },
            foreground: None,
            background: None,
            handoff: ColorReportHandoff::default(),
            change: None,
        }
    }

    /// The mode of the colors the last batch reported, once.
    pub(super) fn take_change(&mut self) -> Option<ColorMode> {
        self.change.take()
    }

    pub(super) fn has_change(&self) -> bool {
        self.change.is_some()
    }

    /// Read the colors again, as after a change report.
    pub(super) fn request_refresh(&mut self) {
        // On focus regain, retry a missing ownership reply before enabling
        // reporting. Only an owned subscription can query colors directly.
        self.phase = match self.phase {
            Phase::AwaitReset => Phase::Probe,
            Phase::Listening => Phase::Refresh,
            phase => phase,
        };
    }

    /// Send the query batch that the phase calls for, once the input
    /// reader is at a boundary. Called before each poll of `stream`.
    pub(super) fn query(&mut self, stream: &TerminalEventStream) {
        let (parts, next): (&[&[u8]], _) = match self.phase {
            Phase::Probe => (&[STATUS, DA1], Phase::AwaitReset),
            Phase::Enable => (&[ENABLE, COLOR_QUERY, STATUS, DA1], Phase::Listening),
            Phase::Refresh => (&[COLOR_QUERY, STATUS, DA1], Phase::Listening),
            Phase::Off | Phase::AwaitReset | Phase::Listening => return,
        };
        // A false answer is retried at the next poll.
        if stream.prepare_color_query() {
            self.foreground = None;
            self.background = None;
            self.phase = next;
            if send(parts).is_err() {
                self.disable();
            }
        }
    }

    pub(super) fn report(&mut self, event: TerminalEvent) {
        match (self.phase, event) {
            // An earlier batch can still report "set" after we disabled reporting.
            (Phase::AwaitReset, TerminalEvent::ColorSchemeReporting(2)) => {
                self.phase = Phase::Enable;
            }
            (Phase::Listening, TerminalEvent::ColorSchemeChanged) => self.request_refresh(),
            (
                Phase::Listening,
                TerminalEvent::Color {
                    slot,
                    color: Some(Color::Rgb { r, g, b }),
                },
            ) => self.record(slot, (r, g, b)),
            (Phase::Listening, TerminalEvent::ColorSchemeReporting(1)) => self.finish_batch(),
            _ => {}
        }
    }

    fn record(&mut self, slot: u8, rgb: (u8, u8, u8)) {
        match slot {
            10 => self.foreground = Some(rgb),
            11 => self.background = Some(rgb),
            _ => {}
        }
    }

    /// The status reply ends the batch. A batch with no background changes
    /// nothing.
    fn finish_batch(&mut self) {
        let foreground = self.foreground.take();
        if let Some(background) = self.background.take() {
            self.change = Some(ColorMode::from_terminal_colors(foreground, background));
        }
    }

    /// Turn 2031 off if the TUI turned it on.
    pub(super) fn disable(&mut self) {
        if matches!(self.phase, Phase::Listening | Phase::Refresh) {
            let _ = send(&[DISABLE]);
        }
        if self.phase != Phase::Off {
            self.phase = Phase::Probe;
        }
    }

    /// Give the terminal to a child: turn 2031 off, stop `stream`'s
    /// reader, and wait for the replies to queries in flight, so none
    /// reaches the child. On a timeout the child still runs.
    pub(super) fn handoff(&mut self, stream: Option<TerminalEventStream>) {
        self.disable();
        drop(stream);
        if self.phase != Phase::Off {
            let _ = self.handoff.drain(HANDOFF_TIMEOUT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(slot: u8, (r, g, b): (u8, u8, u8)) -> TerminalEvent {
        TerminalEvent::Color {
            slot,
            color: Some(Color::Rgb { r, g, b }),
        }
    }

    fn listening() -> SchemeFollower {
        SchemeFollower {
            phase: Phase::Listening,
            ..SchemeFollower::new(true)
        }
    }

    #[test]
    fn the_status_reply_ends_a_batch_with_the_mode_of_its_colors() {
        let mut follower = listening();

        follower.report(color(10, (0x1f, 0x1f, 0x1f)));
        follower.report(color(11, (0xfa, 0xfa, 0xfa)));
        assert_eq!(follower.take_change(), None);
        follower.report(TerminalEvent::ColorSchemeReporting(1));

        assert_eq!(follower.take_change(), Some(ColorMode::Light));
    }

    #[test]
    fn a_batch_without_a_background_changes_nothing() {
        let mut follower = listening();

        follower.report(color(10, (0x1f, 0x1f, 0x1f)));
        follower.report(TerminalEvent::ColorSchemeReporting(1));

        assert_eq!(follower.take_change(), None);
    }
}
