use ember_module::{Effect, Outcome, Problem, Result, Text, Value, from_value};
use serde::Deserialize;

use crate::State;
use crate::client::{Client, identifier, text};
use crate::plan::{Plan, token};

#[derive(Deserialize)]
struct Args {
    name: String,
    encoding: Option<String>,
    collation: Option<String>,
    state: State,
}

pub fn validate(args: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    for field in ["encoding", "collation"] {
        if let Some(value) = args.get(field).and_then(Value::as_str)
            && !token(value)
        {
            problems.push(Problem::new(
                field,
                format!("`{value}` is not a {field} name"),
            ));
        }
    }
    problems
}

fn same(wanted: &Option<String>, current: &Option<String>) -> bool {
    let normal = |name: &str| name.to_lowercase().replace("utf8mb3", "utf8");
    match (wanted, current) {
        (None, _) => true,
        (Some(wanted), Some(current)) => normal(wanted) == normal(current),
        (Some(_), None) => false,
    }
}

pub fn run(client: &mut Client, args: &Value, check: bool) -> Result<Outcome> {
    let args: Args = from_value(args)?;
    let rows = client.query(&format!(
        "SELECT DEFAULT_CHARACTER_SET_NAME, DEFAULT_COLLATION_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = {}",
        client.quote(&args.name)
    ))?;
    let current = rows
        .first()
        .map(|row| (row.first().and_then(text), row.get(1).and_then(text)));
    let db = identifier(&args.name);
    let shown = || Text::new().plain("database ").name(&args.name);
    let mut options = String::new();
    if let Some(encoding) = &args.encoding {
        options.push_str(&format!(" CHARACTER SET {encoding}"));
    }
    if let Some(collation) = &args.collation {
        options.push_str(&format!(" COLLATE {collation}"));
    }
    let mut plan = Plan::default();
    match (args.state, current) {
        (State::Absent, Some(_)) => plan.add(
            format!("DROP DATABASE {db}"),
            Effect::Remove,
            "drop",
            shown(),
        ),
        (State::Present, None) => plan.add(
            format!("CREATE DATABASE {db}{options}"),
            Effect::Add,
            "create",
            shown(),
        ),
        (State::Present, Some((encoding, collation)))
            if !same(&args.encoding, &encoding) || !same(&args.collation, &collation) =>
        {
            plan.add(
                format!("ALTER DATABASE {db}{options}"),
                Effect::Update,
                "change the character set of",
                shown(),
            );
        }
        _ => {}
    }
    plan.apply(
        client,
        check,
        Outcome::unchanged().with("db", args.name.clone()),
    )
}
