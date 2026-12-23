//! Enter / Esc depth-stack actions.

use super::super::action::{Action, Effect};
use super::AppState;

impl AppState {
    /// Apply Enter / Esc on the ViewStack.
    pub(crate) fn dispatch_drill(&mut self, action: Action) -> Effect {
        match action {
            Action::NavEnter => self.nav_enter(),
            Action::NavEsc => self.step_back().unwrap_or(Effect::None),
            _ => Effect::None,
        }
    }
}
