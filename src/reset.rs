//! The "Are you sure?" question before a reset. Only an explicit yes goes on, and only to open Claude
//! Code's own command in a new tab.

use crate::input::{Button, Input};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Asker {
    /// Someone clicked "Use a reset".
    User,
    /// `cmux-usage ask-reset`, run by a script or an agent.
    Agent,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    None,
    OpenReset,
}

#[derive(Default)]
pub struct Reset {
    /// Who opened the question, while it is showing.
    pub asked_by: Option<Asker>,
    /// Why the tab didn't open the last time.
    pub error: Option<String>,
}

impl Reset {
    /// Shows the question. False if it was showing already, which changes nothing.
    pub fn ask(&mut self, by: Asker) -> bool {
        if self.asked_by.is_some() {
            return false;
        }
        *self = Reset { asked_by: Some(by), error: None };
        true
    }

    pub fn on_input(&mut self, input: &Input) -> Action {
        let Some(asker) = self.asked_by else {
            // opening never answers, even with the answer in the same input
            if input.clicked(Button::Reset) {
                self.ask(Asker::User);
            }
            return Action::None;
        };
        // a no in the same input as a yes wins
        if input.clicked(Button::No) || matches!(input.key, Some('n' | 'N' | '\x1b')) {
            self.asked_by = None;
            return Action::None;
        }
        // an agent can type into the tab with `cmux send` but can't click, so its own question
        // takes a click
        let key_yes = asker == Asker::User && matches!(input.key, Some('y' | 'Y'));
        if input.clicked(Button::Yes) || key_yes {
            self.asked_by = None;
            return Action::OpenReset;
        }
        Action::None
    }
}
