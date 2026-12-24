use ember_module::{Effect, Outcome, Result, Text};

use crate::client::Client;

struct Statement {
    sql: String,
    secret: bool,
}

#[derive(Default)]
pub struct Plan {
    statements: Vec<Statement>,
    changes: Vec<(Effect, String, Text)>,
}

impl Plan {
    pub fn add(&mut self, sql: String, effect: Effect, verb: &str, text: Text) {
        self.statements.push(Statement { sql, secret: false });
        self.changes.push((effect, verb.to_owned(), text));
    }

    pub fn add_secret(&mut self, sql: String, effect: Effect, verb: &str, text: Text) {
        self.statements.push(Statement { sql, secret: true });
        self.changes.push((effect, verb.to_owned(), text));
    }

    pub fn apply(self, client: &mut Client, check: bool, mut outcome: Outcome) -> Result<Outcome> {
        if !check {
            for statement in &self.statements {
                if statement.secret {
                    client.query_quietly(&statement.sql)?;
                } else {
                    client.query(&statement.sql)?;
                }
            }
        }
        for (effect, verb, text) in self.changes {
            outcome = outcome.change(effect, verb, text);
        }
        Ok(outcome)
    }
}

pub fn token(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
}
