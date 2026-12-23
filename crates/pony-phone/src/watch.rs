use std::collections::HashMap;

use pony_protocol::daemon::{SessionInfo, SessionState};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// A call waits for the user.
    NeedsYou,
    Done,
    /// An earlier notice about the session no longer counts.
    Settled,
}

/// Something about a session that the phone should show while its screen is off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub session_id: String,
    pub kind: NoticeKind,
    pub title: String,
    pub project: String,
}

/// Finds out from the states of the sessions what the user has to know.
#[derive(Default)]
pub struct Watch {
    states: HashMap<String, SessionState>,
}

impl Watch {
    pub fn see(&mut self, session: &SessionInfo) -> Option<Notice> {
        use SessionState::{Idle, NeedsYou, Working};
        let id = &session.session_id;
        let before = self.states.insert(id.clone(), session.state);
        let kind = match (before, session.state) {
            // It can have happened while the phone was not connected.
            (None, NeedsYou) => NoticeKind::NeedsYou,
            (None, _) => return None,
            (Some(before), now) if before == now => return None,
            (Some(_), NeedsYou) => NoticeKind::NeedsYou,
            (Some(_), Idle) => NoticeKind::Done,
            (Some(_), Working) => NoticeKind::Settled,
        };
        let name = session.name.as_deref().filter(|name| !name.is_empty());
        let first = session.preview.lines().next().unwrap_or_default().trim();
        let folder = session.cwd.to_string_lossy();
        let folder = folder.trim_end_matches(['/', '\\']);
        Some(Notice {
            session_id: id.clone(),
            kind,
            title: match name.unwrap_or(first) {
                "" => "New session".into(),
                title => title.into(),
            },
            // The path can be of another system than the phone's.
            project: folder.rsplit(['/', '\\']).next().unwrap_or(folder).into(),
        })
    }

    /// Whether a session works or waits for an answer, so that something can happen soon.
    pub fn is_active(&self) -> bool {
        self.states
            .values()
            .any(|state| *state != SessionState::Idle)
    }

    pub fn clear(&mut self) {
        self.states.clear();
    }
}

#[cfg(test)]
pub(crate) fn session(id: &str, state: SessionState) -> SessionInfo {
    serde_json::from_value(serde_json::json!({
        "session_id": id, "cwd": "C:\\Users\\u\\game", "name": null, "preview": "Fix it\nnow",
        "created_ms": 1, "updated_ms": 2, "loaded": true, "archived": false, "state": state,
        "model": "m", "effort": "medium", "mode": "ask",
        "usage": pony_protocol::Usage::default(), "cost_usd": 0.0, "cost_incomplete": false,
        "context_tokens": 0, "context_limit": null, "agents": [], "background": [],
    }))
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_that_matter_are_told() {
        let mut watch = Watch::default();
        let mut see = |state| watch.see(&session("s", state)).map(|notice| notice.kind);
        assert_eq!(see(SessionState::Idle), None);
        assert_eq!(see(SessionState::Working), Some(NoticeKind::Settled));
        assert_eq!(see(SessionState::NeedsYou), Some(NoticeKind::NeedsYou));
        assert_eq!(see(SessionState::NeedsYou), None);
        assert_eq!(see(SessionState::Working), Some(NoticeKind::Settled));
        assert_eq!(see(SessionState::Idle), Some(NoticeKind::Done));
        assert!(!watch.is_active());
    }

    #[test]
    fn a_question_from_before_the_connection_is_told_with_names() {
        let notice = Watch::default()
            .see(&session("s", SessionState::NeedsYou))
            .unwrap();
        assert_eq!(
            (notice.title.as_str(), notice.project.as_str()),
            ("Fix it", "game")
        );
    }
}
