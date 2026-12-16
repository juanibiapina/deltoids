//! The discard menu: a [`ConfirmPopup`] over the files the sidebar
//! selects. It opens while a worker reads the selection, showing the
//! repository's choices with none available, and takes the worker's
//! answer when it arrives.

use crate::cli::browse::confirm::{Choice, ConfirmPopup};
use crate::cli::browse::vcs::{DiscardChoice, PendingDiscard};

const TITLE: &str = "Discard changes";
const VERB: &str = "choose";

/// Where the menu is: waiting for the worker, unable to discard, or
/// holding the selection the worker read.
#[derive(Debug)]
pub(super) enum DiscardStep {
    Checking,
    Unavailable,
    Ready(PendingDiscard),
}

/// The menu while the worker reads the selection.
pub(super) fn checking(placeholders: &[DiscardChoice]) -> ConfirmPopup {
    unavailable(placeholders, "Checking discard…")
}

/// The menu that cannot discard, saying why.
pub(super) fn unavailable(placeholders: &[DiscardChoice], reason: &str) -> ConfirmPopup {
    ConfirmPopup::new(TITLE, VERB)
        .intro("")
        .choices(rows(placeholders))
        .status(reason)
}

/// The menu over the selection the worker read.
pub(super) fn ready(pending: &PendingDiscard) -> ConfirmPopup {
    let choices = pending.choices();
    let popup = ConfirmPopup::new(TITLE, VERB)
        .intro(pending.label())
        .choices(rows(choices));
    if choices.iter().any(|choice| choice.available) {
        popup
    } else {
        popup.status("No changes to discard")
    }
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
