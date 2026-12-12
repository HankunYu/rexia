//! Sessions in the sidebar: rename, move and close them from a row's right-click menu,
//! close them from the button under the pointer, and drag rows to reorder them
//! (`session.move`; every client sees the order).
use super::{
    Workspace,
    actions::Target,
    context_menu::{Command, ContextMenu, Item},
    overlay::RenameTarget,
};
use gpui::{Context, Pixels, Point, Window};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SessionCommand {
    Rename,
    MoveUp,
    MoveDown,
    Close,
}

impl Workspace {
    /// The sessions of `host`, in the server's order.
    pub fn session_order(&self, host: usize) -> Vec<String> {
        self.hosts
            .get(host)
            .map(|h| {
                h.handle
                    .snapshot()
                    .sessions
                    .iter()
                    .map(|s| s.session_id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Next Session and Previous Session. They stay on the active host unless Cycle
    /// sessions on all hosts is on; then they go through every host the sidebar shows,
    /// in its order. Returns false when there's no session to go to.
    pub(super) fn cycle_session(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let all_hosts = self.settings.interface.cycle_all_hosts;
        let mut sessions = Vec::new();
        let mut active_start = 0;
        let mut current = None;
        for (index, host) in self.hosts.iter().enumerate() {
            let active = index == self.active;
            if !active && !all_hosts {
                continue;
            }
            let model = host.handle.snapshot();
            if !active && !self.show_sidebar_host(&host.config.id, &model.connection) {
                continue;
            }
            if active {
                active_start = sessions.len();
            }
            for session in &model.sessions {
                if active && model.selected.as_ref() == Some(&session.session_id) {
                    current = Some(sessions.len());
                }
                sessions.push((index, session.session_id.clone()));
            }
        }
        let Some(next) = cycle_index(sessions.len(), current, active_start, forward) else {
            return false;
        };
        let (host, id) = sessions.swap_remove(next);
        self.select_session(host, id, cx);
        true
    }

    /// Right-click on a session row.
    pub fn open_session_menu(
        &mut self,
        host: usize,
        session: String,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let order = self.session_order(host);
        let place = order.iter().position(|s| *s == session);
        let item = |label: &str, command: SessionCommand, enabled: bool| Item {
            label: label.to_owned(),
            command: Command::Session(command, host, session.clone()),
            enabled,
            shortcut: None,
        };
        let groups = vec![
            vec![item("Rename Session…", SessionCommand::Rename, true)],
            vec![
                item(
                    "Move Up",
                    SessionCommand::MoveUp,
                    place.is_some_and(|p| p > 0),
                ),
                item(
                    "Move Down",
                    SessionCommand::MoveDown,
                    place.is_some_and(|p| p + 1 < order.len()),
                ),
            ],
            vec![item("Close Session…", SessionCommand::Close, true)],
        ];
        self.context_menu = Some(Box::new(ContextMenu::new(session.clone(), at, groups)));
        cx.notify();
    }

    pub(super) fn session_command(
        &mut self,
        command: SessionCommand,
        host: usize,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            SessionCommand::Rename => self.rename_session(host, id, window, cx),
            SessionCommand::MoveUp => self.move_session(host, &id, -1),
            SessionCommand::MoveDown => self.move_session(host, &id, 1),
            SessionCommand::Close => self.close_session(host, id, window, cx),
        }
    }

    /// Rename a session, on whichever host it's on.
    pub fn rename_session(
        &mut self,
        host: usize,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if host != self.active {
            self.switch_host(host, cx);
        }
        let label = self
            .model()
            .session(&id)
            .map(|s| s.label.clone())
            .unwrap_or_default();
        self.open_rename(RenameTarget::Session(id), label, window, cx);
    }

    /// Close a session: Close Session asks first, naming busy programs.
    pub fn close_session(
        &mut self,
        host: usize,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if host != self.active {
            self.switch_host(host, cx);
        }
        let target = Target {
            session_id: Some(id),
            block_id: None,
        };
        if let Err((_, why)) =
            self.run_action("session.close", Value::Null, "sidebar", target, window, cx)
        {
            self.notice = Some(why);
        }
    }

    /// Move a session `by` places in its host's order.
    pub fn move_session(&mut self, host: usize, id: &str, by: isize) {
        let order = self.session_order(host);
        let Some(at) = order.iter().position(|s| s == id) else {
            return;
        };
        let to = at
            .saturating_add_signed(by)
            .min(order.len().saturating_sub(1));
        if to == at {
            return;
        }
        // Moving down lands before the session after the one it passes.
        let before = if to > at {
            order.get(to + 1)
        } else {
            order.get(to)
        };
        self.place_session(host, id, before.cloned());
    }

    /// Put a session just before `before`, or last.
    pub(super) fn place_session(&mut self, host: usize, id: &str, before: Option<String>) {
        if before.as_deref() == Some(id) {
            return;
        }
        let mut payload = json!({"session_id": id});
        if let Some(before) = before {
            payload["before_session_id"] = json!(before);
        }
        if let Some(entry) = self.hosts.get(host) {
            entry.handle.call("session.move", payload);
        }
    }
}

/// The position after or before `current` in a ring of `len` sessions. With nothing
/// selected, forward lands on `start` and backward on the session before it.
fn cycle_index(len: usize, current: Option<usize>, start: usize, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let next = match (current, forward) {
        (Some(current), true) => current + 1,
        (Some(current), false) => current + len - 1,
        (None, true) => start,
        (None, false) => start + len - 1,
    };
    Some(next % len)
}

#[cfg(test)]
mod tests {
    use super::cycle_index;

    #[test]
    fn cycling_wraps_around_both_ways() {
        assert_eq!(cycle_index(0, None, 0, true), None);
        assert_eq!(cycle_index(3, Some(1), 0, true), Some(2));
        assert_eq!(cycle_index(3, Some(2), 0, true), Some(0));
        assert_eq!(cycle_index(3, Some(0), 0, false), Some(2));
        assert_eq!(cycle_index(1, Some(0), 0, true), Some(0));
    }

    #[test]
    fn with_nothing_selected_cycling_starts_at_the_active_host() {
        assert_eq!(cycle_index(5, None, 2, true), Some(2));
        assert_eq!(cycle_index(5, None, 2, false), Some(1));
        assert_eq!(cycle_index(5, None, 0, false), Some(4));
    }
}
