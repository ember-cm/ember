use std::time::Duration;

use ember_protocol::{Change, Notice, Text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Changed,
    Skipped,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ok(Option<Said>),
    Changed,
    Skipped(Skip),
    Failed(Failure),
}

impl Outcome {
    pub fn status(&self) -> Status {
        match self {
            Self::Ok(_) => Status::Ok,
            Self::Changed => Status::Changed,
            Self::Skipped(_) => Status::Skipped,
            Self::Failed(_) => Status::Failed,
        }
    }

    pub fn unknown(&self) -> bool {
        matches!(
            self,
            Self::Skipped(Skip::Unknown(_) | Skip::WouldRetry { .. })
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Shown(String),
    Hidden,
}

impl Said {
    pub fn text(&self) -> &str {
        match self {
            Self::Shown(text) => text,
            Self::Hidden => "hidden because it contains secrets",
        }
    }
}

pub fn one_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    Expression(String),
    Value,
}

impl Condition {
    pub fn expression(text: &str) -> Self {
        Self::Expression(one_line(text))
    }

    pub fn text(&self, verdict: &str) -> Text {
        match self {
            Self::Expression(expression) => Text::new().name(expression).plain(verdict),
            Self::Value => Text::new().plain("the condition").plain(verdict),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unmet {
    Still(Condition, Vec<Seen>),
    Error(String),
}

impl Unmet {
    pub fn text(&self) -> Text {
        match self {
            Self::Still(condition, seen) if seen.is_empty() => condition.text(" is still false"),
            Self::Still(condition, seen) => {
                let mut text = condition.text(" is still false").plain(" (");
                for (at, found) in seen.iter().enumerate() {
                    let gap = if at == 0 { "" } else { ", " };
                    text = text
                        .plain(gap)
                        .plain(&found.path)
                        .plain(" = ")
                        .plain(found.shown());
                }
                text.plain(")")
            }
            Self::Error(message) => Text::new().plain(message),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub path: String,
    pub value: Option<Said>,
}

impl Seen {
    pub fn shown(&self) -> &str {
        match &self.value {
            None => "undefined",
            Some(Said::Hidden) => "hidden",
            Some(Said::Shown(text)) => text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    Condition(Condition),
    Module(Text),
    Unknown(Text),
    NoItems,
    WouldRetry { unmet: Unmet, retries: u32 },
}

impl Skip {
    pub fn text(&self) -> Text {
        match self {
            Self::Condition(condition) => condition.text(" is false"),
            Self::Module(reason) | Self::Unknown(reason) => reason.clone(),
            Self::NoItems => Text::new().plain("the loop has no items"),
            Self::WouldRetry { unmet, retries } => unmet.text().plain(match retries {
                0 => "; the run would not retry".to_owned(),
                1 => "; the run would retry once".to_owned(),
                retries => format!("; the run would retry up to {retries} times"),
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Error(String),
    Exit {
        code: i64,
        message: Option<String>,
    },
    Unexplained,
    Retries {
        unmet: Unmet,
        attempts: usize,
    },
    Assertion {
        condition: Condition,
        message: Option<Said>,
    },
    Fail(Option<Said>),
}

impl Failure {
    pub fn text(&self) -> Text {
        match self {
            Self::Error(message) => Text::new().plain(message),
            Self::Exit { code, message } => {
                let text = Text::new().plain(format!("exit code {code}"));
                match message {
                    Some(message) => text.plain(": ").plain(message),
                    None => text,
                }
            }
            Self::Unexplained => Text::new().plain("no reason given"),
            Self::Retries { unmet, attempts } => unmet.text().plain(format!(
                " after {attempts} {}",
                if *attempts == 1 {
                    "attempt"
                } else {
                    "attempts"
                }
            )),
            Self::Assertion { condition, message } => {
                let verdict = condition.text(" is false");
                match message {
                    Some(message) => Text::new()
                        .plain(message.text())
                        .plain(" (")
                        .then(verdict)
                        .plain(")"),
                    None => Text::new().plain("assertion failed: ").then(verdict),
                }
            }
            Self::Fail(message) => Text::new().plain(
                message
                    .as_ref()
                    .map_or("the task fails on purpose", Said::text),
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    Shown(String),
    Hidden,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Changes {
    Listed(Vec<Change>),
    Hidden,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Diff {
    Lines { lines: Vec<String>, more: usize },
    Binary,
    Hidden,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub outcome: Outcome,
    pub attempts: usize,
    pub label: Option<Label>,
    pub changes: Changes,
    pub diff: Option<Diff>,
    pub output: Option<String>,
}

impl Entry {
    pub fn new(outcome: Outcome) -> Self {
        Self {
            outcome,
            attempts: 1,
            label: None,
            changes: Changes::Listed(Vec::new()),
            diff: None,
            output: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NotRemembered(String),
    NotCleared(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub path: String,
    pub place: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub host: String,
    pub name: String,
    pub status: Status,
    pub entries: Vec<Entry>,
    pub problems: Vec<Problem>,
    pub lost: Option<String>,
    pub elapsed: Duration,
    pub sources: Vec<Source>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub ok: usize,
    pub changed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub ignored: usize,
    pub rescued: usize,
    pub unknown: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    Done(Tally),
    Unreachable,
    LeftOut,
    Halted(Tally),
    NotClosed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    pub host: String,
    pub ending: Ending,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    Runs,
    Forgotten { check: bool },
    Stays,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Earlier {
    pub host: String,
    pub notified: i64,
    pub handler: Notice,
    pub fate: Fate,
}
