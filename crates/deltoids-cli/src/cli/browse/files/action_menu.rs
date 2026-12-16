//! The discard menu: a [`ConfirmPopup`] over the files the sidebar
//! selects. It opens while a worker reads the selection, showing the
//! repository's choices with none available, and takes the worker's
//! answer when it arrives.

use crate::cli::browse::confirm::{Choice, ConfirmPopup};
use crate::cli::browse::vcs::{DiscardChoice, PendingDiscard};

const TITLE: &str = "Discard changes";
const VERB: &str = "choose";

/// The discard menu: the popup, and the step that drew it.
#[derive(Debug)]
pub(super) struct DiscardMenu {
    pub(super) popup: ConfirmPopup,
    pub(super) step: DiscardStep,
}

/// Where the menu is: waiting for the worker, unable to discard, or
/// holding the selection the worker read.
#[derive(Debug)]
pub(super) enum DiscardStep {
    Checking,
    Unavailable,
    Ready(PendingDiscard),
}

impl DiscardMenu {
    /// The menu while the worker reads the selection.
    pub(super) fn checking(placeholders: &[DiscardChoice]) -> Self {
        Self {
            popup: unavailable_popup(placeholders, "Checking discard…"),
            step: DiscardStep::Checking,
        }
    }

    /// The menu that cannot discard, saying why.
    pub(super) fn unavailable(placeholders: &[DiscardChoice], reason: &str) -> Self {
        Self {
            popup: unavailable_popup(placeholders, reason),
            step: DiscardStep::Unavailable,
        }
    }

    /// The menu over the selection the worker read.
    pub(super) fn ready(pending: PendingDiscard) -> Self {
        let choices = pending.choices();
        let popup = ConfirmPopup::new(TITLE, VERB)
            .intro(pending.label())
            .choices(rows(choices));
        let popup = if choices.iter().any(|choice| choice.available) {
            popup
        } else {
            popup.status("No changes to discard")
        };
        Self {
            popup,
            step: DiscardStep::Ready(pending),
        }
    }
}

fn unavailable_popup(placeholders: &[DiscardChoice], reason: &str) -> ConfirmPopup {
    ConfirmPopup::new(TITLE, VERB)
        .intro("")
        .choices(rows(placeholders))
        .status(reason)
}

fn rows(choices: &[DiscardChoice]) -> Vec<Choice> {
    choices
        .iter()
        .map(|choice| Choice {
            label: choice.label.into(),
            detail: choice.description.into(),
            available: choice.available,
        })
        .collect()
}
