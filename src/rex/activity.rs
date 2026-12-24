//! What programs in a terminal report about themselves (Program Status Protocol, OSC 7501),
//! and the terminal events that arrive as `block_event`s on the control connection.
use super::data::TERMINAL_CREATOR;
use serde_json::Value;
use std::collections::BTreeMap;

/// A record's state. Ordered by urgency: a tab shows its most urgent record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProgramState {
    #[default]
    Idle,
    Done,
    Working,
    Error,
    Blocked,
}

impl ProgramState {
    /// Unknown states read as idle, so a newer server's states never raise an alarm.
    pub fn parse(value: &str) -> Self {
        match value {
            "working" => Self::Working,
            "done" => Self::Done,
            "blocked" => Self::Blocked,
            "error" => Self::Error,
            _ => Self::Idle,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Done => "Done",
            Self::Working => "Working",
            Self::Error => "Error",
            Self::Blocked => "Needs attention",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockedKind {
    Permission,
    Question,
    Auth,
}

impl BlockedKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Permission => "Needs approval",
            Self::Question => "Question",
            Self::Auth => "Needs sign-in",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusRecord {
    pub state: ProgramState,
    pub kind: Option<BlockedKind>,
    pub progress: Option<u8>,
    /// The program that reported, as `effective_app` (or `app`) names it.
    pub app: Option<String>,
    /// The program's own words; shown only as plain text.
    pub title: Option<String>,
    pub msg: Option<String>,
    pub updated_at: Option<String>,
}

impl StatusRecord {
    pub fn parse(value: &Value) -> Self {
        let text = |key: &str| {
            value[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Self {
            state: ProgramState::parse(value["state"].as_str().unwrap_or_default()),
            kind: match value["kind"].as_str() {
                Some("permission") => Some(BlockedKind::Permission),
                Some("question") => Some(BlockedKind::Question),
                Some("auth") => Some(BlockedKind::Auth),
                _ => None,
            },
            progress: value["progress"].as_u64().map(|p| p.min(100) as u8),
            app: text("effective_app").or_else(|| text("app")),
            title: text("title"),
            msg: text("msg"),
            updated_at: text("updated_at"),
        }
    }

    /// When the program reported this, in seconds since 1970.
    pub fn updated_secs(&self) -> Option<i64> {
        unix_seconds(self.updated_at.as_deref()?)
    }

    /// The word a tab shows for this record.
    pub fn badge(&self) -> &'static str {
        match (self.state, self.kind) {
            (ProgramState::Blocked, Some(kind)) => kind.label(),
            (ProgramState::Blocked, None) => "Needs input",
            (state, _) => state.name(),
        }
    }
}

/// An RFC 3339 time, as the server writes `updated_at`, in seconds since 1970.
pub fn unix_seconds(text: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let digits = text.get(range)?;
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| digits.parse().ok())?
    };
    let bytes = text.as_bytes();
    let separators = [(4, b'-'), (7, b'-'), (13, b':'), (16, b':')];
    if separators
        .iter()
        .any(|(at, byte)| bytes.get(*at) != Some(byte))
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
    {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    // The zone follows the seconds and any fraction of one.
    let zone = text[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes() {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let at = text.len() - 5;
            let seconds = number(at..at + 2)? * 3600 + number(at + 3..at + 5)? * 60;
            if *sign == b'-' { -seconds } else { seconds }
        }
        _ => return None,
    };
    // Days since 1970 of a date in the Gregorian calendar, counting years from March.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// The time now, in seconds since 1970.
pub fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// How long ago something happened, in a word or two: "now", "5m ago", "3h ago", "2d ago".
pub fn ago(seconds: i64) -> String {
    match seconds {
        ..60 => "now".into(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86_400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

/// The most urgent record of a block, which decides its tab indicator.
pub fn summary(records: &BTreeMap<String, StatusRecord>) -> Option<&StatusRecord> {
    records.values().max_by_key(|r| r.state)
}

/// The name to show for a process: the basename of the first of `script`, `argv0` and
/// `name` that is present, without a login shell's leading `-`.
pub fn program_name(process: &Value) -> Option<String> {
    ["script", "argv0", "name"]
        .iter()
        .filter_map(|key| process[*key].as_str())
        .find(|s| !s.is_empty())
        .map(|s| s.rsplit('/').next().unwrap_or(s).trim_start_matches('-'))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Process {
    pub name: Option<String>,
    /// Foreground script, invocation, and executable identities reported by the server.
    /// Keep these separate from the display name so launchers can be unwrapped.
    pub identities: Vec<String>,
    pub cwd: Option<String>,
    /// The foreground process and its ancestors.
    pub pids: Vec<u64>,
}

impl Process {
    pub fn parse(payload: &Value) -> Self {
        let foreground = &payload["foreground"];
        let ancestors = || payload["ancestors"].as_array().into_iter().flatten();
        let mut pids: Vec<u64> = foreground["pid"].as_u64().into_iter().collect();
        pids.extend(ancestors().filter_map(|a| a["pid"].as_u64()));
        let name = program_name(foreground);
        // Git can make its delta pager the foreground process. Standalone tools
        // named delta (including DeltaDB) still keep their own identity.
        let git_pager = name.as_deref() == Some("delta")
            && ancestors().any(|a| program_name(a).as_deref() == Some("git"));
        let identities = if git_pager {
            vec!["git".into()]
        } else {
            ["script", "path", "invoked_path", "argv0", "name"]
                .into_iter()
                .filter_map(|key| foreground[key].as_str().filter(|value| !value.is_empty()))
                .map(str::to_owned)
                .collect()
        };
        Self {
            name: if git_pager { Some("git".into()) } else { name },
            identities,
            cwd: foreground["cwd"].as_str().map(str::to_owned),
            pids,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockEvent {
    StatusChanged {
        id: String,
        record: StatusRecord,
    },
    StatusRemoved {
        ids: Vec<String>,
    },
    Process(Process),
    /// A program set the title (empty: cleared), with the pid that set it.
    Title {
        text: String,
        owner: Option<u64>,
    },
    Pwd(String),
    Notification {
        title: String,
        body: String,
    },
    Progress {
        state: String,
        progress: Option<u8>,
    },
    Bell,
    Exited {
        code: i64,
    },
}

/// A terminal `block_event`'s block and meaning; none for other creators and events.
pub fn parse_block_event(payload: &Value) -> Option<(String, BlockEvent)> {
    if payload["creator_name"] != TERMINAL_CREATOR {
        return None;
    }
    let block = payload["block_id"].as_str()?.to_owned();
    let inner = &payload["payload"];
    let event = match payload["name"].as_str()? {
        "program_status_changed" => BlockEvent::StatusChanged {
            id: inner["id"].as_str().unwrap_or_default().to_owned(),
            record: StatusRecord::parse(&inner["record"]),
        },
        "program_status_removed" => BlockEvent::StatusRemoved {
            ids: inner["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|id| id.as_str().unwrap_or_default().to_owned())
                .collect(),
        },
        "process_changed" => BlockEvent::Process(Process::parse(inner)),
        "title_changed" => BlockEvent::Title {
            text: inner["title"].as_str().unwrap_or_default().to_owned(),
            owner: inner["owner"]["pid"].as_u64(),
        },
        "pwd_changed" => BlockEvent::Pwd(pwd_path(inner["pwd"].as_str().unwrap_or_default())),
        "desktop_notification" => BlockEvent::Notification {
            title: inner["title"].as_str().unwrap_or_default().to_owned(),
            body: inner["body"].as_str().unwrap_or_default().to_owned(),
        },
        "progress_report" => BlockEvent::Progress {
            state: inner["state"].as_str().unwrap_or_default().to_owned(),
            progress: inner["progress"].as_u64().map(|p| p.min(100) as u8),
        },
        "bell" => BlockEvent::Bell,
        "child_exited" => BlockEvent::Exited {
            code: inner["exit_code"].as_i64().unwrap_or(0),
        },
        _ => return None,
    };
    Some((block, event))
}

/// `program_status` replies: every record by id (the root record has an empty id).
pub fn parse_status(reply: &Value) -> BTreeMap<String, StatusRecord> {
    reply["records"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|record| {
            (
                record["id"].as_str().unwrap_or_default().to_owned(),
                StatusRecord::parse(record),
            )
        })
        .collect()
}

/// OSC 7 reports `file://host/path`; the path is what's useful to show.
pub fn pwd_path(value: &str) -> String {
    let Some(rest) = value.strip_prefix("file://") else {
        return value.to_owned();
    };
    let path = rest.find('/').map_or("/", |i| &rest[i..]);
    percent_decode(path)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_times_read_as_seconds() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            unix_seconds("2026-12-22T18:46:16.250993551Z"),
            Some(1797965176)
        );
        assert_eq!(unix_seconds("2026-12-22T19:46:16+01:00"), Some(1797965176));
        assert_eq!(
            unix_seconds("2026-12-22T13:16:16.5-05:30"),
            Some(1797965176)
        );
        assert_eq!(unix_seconds("2024-02-29T23:59:59Z"), Some(1709251199));
        for bad in [
            "",
            "x",
            "2026-12-22",
            "2026-12-22T18:46:16",
            "2026-13-01T00:00:00Z",
        ] {
            assert_eq!(unix_seconds(bad), None, "{bad}");
        }
        assert_eq!(ago(5), "now");
        assert_eq!(ago(5 * 60 + 9), "5m ago");
        assert_eq!(ago(3 * 3600 + 59), "3h ago");
        assert_eq!(ago(2 * 86_400 + 1), "2d ago");
    }

    fn event(name: &str, payload: Value) -> Value {
        json!({"block_id": "b", "creator_name": TERMINAL_CREATOR, "name": name, "payload": payload})
    }

    #[test]
    fn status_records_parse_and_rank() {
        let (block, parsed) = parse_block_event(&event(
            "program_status_changed",
            json!({"id": "", "record": {"state": "blocked", "kind": "permission",
                "app": "claude", "msg": "Allow edit?", "updated_at": "2026-11-14T00:00:00Z"}}),
        ))
        .unwrap();
        assert_eq!(block, "b");
        let BlockEvent::StatusChanged { record, .. } = parsed else {
            panic!("status event")
        };
        assert_eq!(record.badge(), "Needs approval");
        assert_eq!(record.app.as_deref(), Some("claude"));

        let mut records = BTreeMap::new();
        records.insert(
            "a".into(),
            StatusRecord::parse(&json!({"state": "working", "progress": 40})),
        );
        records.insert("b".into(), record);
        records.insert(
            "c".into(),
            StatusRecord::parse(&json!({"state": "from-the-future"})),
        );
        assert_eq!(summary(&records).unwrap().state, ProgramState::Blocked);
        assert_eq!(records["a"].progress, Some(40));
        assert_eq!(records["c"].state, ProgramState::Idle);
    }

    #[test]
    fn process_title_and_pwd() {
        let (_, process) = parse_block_event(&event(
            "process_changed",
            json!({"foreground": {"pid": 9, "name": "node", "script": "/usr/lib/claude/cli.js",
                "cwd": "/home/me"}, "ancestors": [{"pid": 3, "argv0": "-zsh"}]}),
        ))
        .unwrap();
        assert_eq!(
            process,
            BlockEvent::Process(Process {
                name: Some("cli.js".into()),
                identities: vec!["/usr/lib/claude/cli.js".into(), "node".into()],
                cwd: Some("/home/me".into()),
                pids: vec![9, 3],
            })
        );
        assert_eq!(
            program_name(&json!({"argv0": "-zsh"})).as_deref(),
            Some("zsh")
        );
        let (_, pwd) = parse_block_event(&event(
            "pwd_changed",
            json!({"pwd": "file://box/home/me/my%20dir"}),
        ))
        .unwrap();
        assert_eq!(pwd, BlockEvent::Pwd("/home/me/my dir".into()));
        assert!(
            parse_block_event(&json!({"creator_name": "other", "block_id": "b", "name": "bell"}))
                .is_none()
        );
    }

    #[test]
    fn status_query_reply() {
        let records = parse_status(&json!({"records": [
            {"state": "working", "updated_at": "x"},
            {"id": "build/test", "state": "error", "msg": "2 failed", "updated_at": "x"}]}));
        assert_eq!(records.len(), 2);
        assert_eq!(records["build/test"].msg.as_deref(), Some("2 failed"));
        assert_eq!(records[""].state, ProgramState::Working);
    }
}
