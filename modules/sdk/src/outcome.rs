use crate::Value;
use crate::bindings::ember::module::types::{Change, Part, Skip};
use crate::bindings::{Outcome as RawOutcome, Problem as RawProblem};

pub use crate::bindings::ember::module::types::Effect;

#[derive(Clone, Debug, Default)]
pub struct Text(Vec<Part>);

impl Text {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn plain(mut self, text: impl Into<String>) -> Self {
        self.0.push(Part::Plain(text.into()));
        self
    }

    pub fn name(mut self, text: impl Into<String>) -> Self {
        self.0.push(Part::Name(text.into()));
        self
    }

    pub fn path(mut self, text: impl Into<String>) -> Self {
        self.0.push(Part::Path(text.into()));
        self
    }

    pub fn detail(mut self, text: impl Into<String>) -> Self {
        self.0.push(Part::Detail(text.into()));
        self
    }
}

#[derive(Clone, Debug)]
pub struct Outcome {
    changes: Vec<Change>,
    skipped: Option<Skip>,
    data: Vec<(String, Value)>,
}

impl Outcome {
    pub fn unchanged() -> Self {
        Self {
            changes: Vec::new(),
            skipped: None,
            data: Vec::new(),
        }
    }

    pub fn skipped(reason: Text) -> Self {
        Self {
            skipped: Some(Skip::Because(reason.0)),
            ..Self::unchanged()
        }
    }

    pub fn unknown(reason: Text) -> Self {
        Self {
            skipped: Some(Skip::Unknown(reason.0)),
            ..Self::unchanged()
        }
    }

    pub fn change(mut self, effect: Effect, verb: impl Into<String>, text: Text) -> Self {
        self.changes.push(Change {
            effect,
            verb: verb.into(),
            text: text.0,
        });
        self
    }

    pub fn with(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.data.push((key.into(), value.into()));
        self
    }

    pub fn changed(&self) -> bool {
        !self.changes.is_empty()
    }

    pub(crate) fn into_raw(self) -> RawOutcome {
        let mut data = Vec::new();
        Value::Map(self.data).into_atoms(&mut data);
        RawOutcome {
            changed: !self.changes.is_empty(),
            skipped: self.skipped,
            changes: self.changes,
            data,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    field: String,
    message: String,
    hint: Option<String>,
}

impl Problem {
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
            hint: None,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub(crate) fn into_raw(self) -> RawProblem {
        RawProblem {
            field: self.field,
            message: self.message,
            hint: self.hint,
        }
    }
}
