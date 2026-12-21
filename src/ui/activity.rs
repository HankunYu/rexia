//! Which program reports are news: a state a program just entered, and attention the user
//! hasn't seen yet. A status rexia reads from the server, on connecting or on loading a
//! session's tabs, is how things stand rather than news, unless it differs from what rexia
//! last knew: then it changed while rexia was away.
use crate::rex::{
    activity::{ProgramState, StatusRecord},
    host::HostModel,
};
use std::collections::{HashMap, HashSet};

/// A pane, by its host's index and block ID.
pub type PaneKey = (usize, String);

#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub host: usize,
    pub session: String,
    pub block: String,
    pub record: StatusRecord,
}

#[derive(Default)]
pub struct Tracker {
    states: HashMap<PaneKey, Known>,
    unseen: HashSet<PaneKey>,
}

/// What rexia last knew of a pane.
#[derive(Clone, Copy)]
struct Known {
    state: ProgramState,
    /// The pane's `status_reports` then.
    reports: u64,
}

fn needs_attention(state: ProgramState) -> bool {
    matches!(
        state,
        ProgramState::Blocked | ProgramState::Error | ProgramState::Done
    )
}

impl Tracker {
    /// Compare a host's model with the last one and return the states panes just entered.
    /// Panes entering a state that needs attention become unseen until `seen`.
    pub fn update(&mut self, host: usize, model: &HostModel) -> Vec<Transition> {
        let mut transitions = Vec::new();
        let mut present = HashSet::new();
        for (block, state) in &model.blocks {
            let key = (host, block.clone());
            present.insert(key.clone());
            let previous = self.states.get(&key).copied();
            // A program reported since rexia last looked, rather than rexia reading it.
            let reported = state.status_reports > previous.map_or(0, |known| known.reports);
            // Until its status is read, a pane rexia heard nothing from is as it was:
            // after a reconnect its reports are empty, which isn't the program going idle.
            if !state.status_read && !reported {
                continue;
            }
            let record = state.status().cloned();
            let current = record.as_ref().map_or(ProgramState::Idle, |r| r.state);
            self.states.insert(
                key.clone(),
                Known {
                    state: current,
                    reports: state.status_reports,
                },
            );
            // A finished program rexia hasn't shown yet is news to the user, though not a
            // notification: its tab keeps its mark until they look, as in Rex.
            if previous.is_none() && current == ProgramState::Done {
                self.unseen.insert(key.clone());
            }
            let news = match previous {
                Some(known) => known.state != current,
                // A pane first seen as it was read is adopted as it stands.
                None => reported && current != ProgramState::Idle,
            };
            if !news {
                continue;
            }
            if needs_attention(current) {
                self.unseen.insert(key.clone());
            } else {
                self.unseen.remove(&key);
            }
            if let Some(record) = record {
                transitions.push(Transition {
                    host,
                    session: state.session_id.clone(),
                    block: block.clone(),
                    record,
                });
            }
        }
        // Closed panes leave nothing behind.
        self.states
            .retain(|key, _| key.0 != host || present.contains(key));
        self.unseen
            .retain(|key| key.0 != host || present.contains(key));
        transitions
    }

    /// The user is looking at this pane. Returns whether it held unseen attention.
    pub fn seen(&mut self, key: &PaneKey) -> bool {
        self.unseen.remove(key)
    }

    pub fn is_unseen(&self, key: &PaneKey) -> bool {
        self.unseen.contains(key)
    }

    /// The panes holding attention the user hasn't seen.
    pub fn unseen(&self) -> impl Iterator<Item = &PaneKey> {
        self.unseen.iter()
    }

    pub fn unseen_count(&self) -> usize {
        self.unseen.len()
    }

    pub fn forget_host(&mut self, host: usize) {
        self.states.retain(|key, _| key.0 != host);
        self.unseen.retain(|key| key.0 != host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rex::host::BlockState;
    use ProgramState::{Blocked, Done, Error, Working};
    use std::collections::BTreeMap;

    /// A pane in `state`, as the server said when asked.
    fn read(state: Option<ProgramState>) -> BlockState {
        let mut records = BTreeMap::new();
        if let Some(state) = state {
            records.insert(
                String::new(),
                StatusRecord {
                    state,
                    app: Some("claude".into()),
                    ..Default::default()
                },
            );
        }
        BlockState {
            session_id: "s".into(),
            records,
            status_read: true,
            ..Default::default()
        }
    }

    /// A pane in `state` after its program's `reports`th report.
    fn reported(state: Option<ProgramState>, reports: u64) -> BlockState {
        BlockState {
            status_reports: reports,
            ..read(state)
        }
    }

    /// A pane after a reconnect, before its status is read again.
    fn unread(reports: u64) -> BlockState {
        BlockState {
            status_read: false,
            status_reports: reports,
            ..read(None)
        }
    }

    fn model(panes: &[(&str, BlockState)]) -> HostModel {
        let mut model = HostModel::default();
        for (block, state) in panes {
            model.blocks.insert((*block).into(), state.clone());
        }
        model
    }

    #[test]
    fn statuses_read_after_connecting_are_not_news() {
        let mut tracker = Tracker::default();
        // Connected, with nothing read yet.
        assert!(tracker.update(0, &model(&[])).is_empty());
        // The statuses arrive one pane at a time, long after the connection began.
        let first = tracker.update(0, &model(&[("a", read(Some(Blocked)))]));
        assert!(first.is_empty());
        // So do those of a session whose tabs load later.
        let later = tracker.update(
            0,
            &model(&[("a", read(Some(Blocked))), ("b", read(Some(Done)))]),
        );
        assert!(later.is_empty());
        assert!(tracker.is_unseen(&(0, "b".into())), "done keeps its mark");
        assert!(!tracker.is_unseen(&(0, "a".into())));
    }

    #[test]
    fn what_programs_report_is_news() {
        let mut tracker = Tracker::default();
        tracker.update(0, &model(&[("a", read(Some(Blocked))), ("b", read(None))]));
        let working = tracker.update(
            0,
            &model(&[
                ("a", read(Some(Blocked))),
                ("b", reported(Some(Working), 1)),
            ]),
        );
        assert_eq!(working.len(), 1);
        assert_eq!(working[0].record.state, Working);
        assert_eq!(tracker.unseen_count(), 0, "working needs no attention");

        let done = tracker.update(
            0,
            &model(&[("a", read(Some(Blocked))), ("b", reported(Some(Done), 2))]),
        );
        assert_eq!(done[0].block, "b");
        assert!(tracker.is_unseen(&(0, "b".into())));
        assert!(tracker.seen(&(0, "b".into())));
        assert!(!tracker.seen(&(0, "b".into())));

        // A pane rexia first hears of from its program, such as a new one.
        let fresh = tracker.update(
            0,
            &model(&[
                ("a", read(Some(Blocked))),
                ("b", reported(Some(Done), 2)),
                (
                    "c",
                    BlockState {
                        status_read: false,
                        ..reported(Some(Error), 1)
                    },
                ),
            ]),
        );
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].block, "c");
    }

    #[test]
    fn a_reconnect_tells_only_what_changed_while_away() {
        let mut tracker = Tracker::default();
        tracker.update(
            0,
            &model(&[
                ("a", reported(Some(Working), 1)),
                ("b", reported(Some(Done), 3)),
            ]),
        );
        tracker.seen(&(0, "b".into()));
        // Reconnected: reports are empty until they're read again, which isn't news.
        let waiting = tracker.update(0, &model(&[("a", unread(1)), ("b", unread(3))]));
        assert!(waiting.is_empty());
        // b is as it was; a finished while rexia was away.
        let back = tracker.update(
            0,
            &model(&[
                ("a", reported(Some(Done), 1)),
                ("b", reported(Some(Done), 3)),
            ]),
        );
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].block.as_str(), back[0].record.state), ("a", Done));
        assert!(tracker.is_unseen(&(0, "a".into())));
        assert!(
            !tracker.is_unseen(&(0, "b".into())),
            "a seen mark stays seen"
        );
    }

    #[test]
    fn a_pane_known_only_by_its_title_is_adopted_when_read() {
        let mut tracker = Tracker::default();
        // Its title changed in a session whose tabs aren't loaded: no status yet.
        assert!(tracker.update(0, &model(&[("a", unread(0))])).is_empty());
        let loaded = tracker.update(0, &model(&[("a", read(Some(Done)))]));
        assert!(loaded.is_empty());
        assert!(tracker.is_unseen(&(0, "a".into())));
    }

    #[test]
    fn closed_panes_and_hosts_are_forgotten() {
        let mut tracker = Tracker::default();
        tracker.update(0, &model(&[("a", read(None))]));
        tracker.update(0, &model(&[("a", reported(Some(Error), 1))]));
        assert_eq!(tracker.unseen_count(), 1);
        tracker.update(0, &model(&[]));
        assert_eq!(tracker.unseen_count(), 0);
        tracker.update(1, &model(&[("x", read(None))]));
        tracker.update(1, &model(&[("x", reported(Some(Done), 1))]));
        tracker.forget_host(1);
        assert_eq!(tracker.unseen_count(), 0);
    }
}
