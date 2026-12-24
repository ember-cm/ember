use ember_module::{Effect, Outcome, Problem, Result, Text, Value, from_value};
use serde::Deserialize;

use crate::State;
use crate::client::{Client, text};
use crate::grants::{self, GRANT, Privileges, Target};
use crate::password::{self, Matches};
use crate::plan::{Plan, token};

#[derive(Deserialize)]
struct Args {
    name: String,
    host: String,
    plugin: Option<String>,
    plugin_auth_string: Option<String>,
    #[serde(rename = "priv")]
    privileges: Option<String>,
    state: State,
}

pub fn validate(args: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    if let Some(plugin) = args.get("plugin").and_then(Value::as_str)
        && !token(plugin)
    {
        problems.push(Problem::new(
            "plugin",
            format!("`{plugin}` is not a plugin name"),
        ));
    }
    if args
        .get("plugin_auth_string")
        .is_some_and(|value| *value != Value::Null)
        && args.get("plugin").is_none_or(|value| *value == Value::Null)
    {
        problems.push(
            Problem::new("plugin_auth_string", "`plugin_auth_string` needs `plugin`")
                .hint("set `plugin`, such as caching_sha2_password"),
        );
    }
    if let Some(privileges) = args.get("priv").and_then(Value::as_str)
        && let Err(message) = grants::wanted(privileges)
    {
        problems.push(Problem::new("priv", message));
    }
    problems
}

fn identified(plugin: &str, password: Option<&str>, client: &Client) -> String {
    match password {
        Some(password) => format!(" IDENTIFIED WITH {plugin} BY {}", client.quote(password)),
        None => format!(" IDENTIFIED WITH {plugin}"),
    }
}

fn listed(privileges: &[&String]) -> String {
    privileges
        .iter()
        .map(|privilege| {
            if privilege.as_str() == GRANT {
                "GRANT OPTION"
            } else {
                privilege.as_str()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn grant(plan: &mut Plan, account: &str, target: &Target, privileges: &[&String]) {
    let option = privileges
        .iter()
        .any(|privilege| privilege.as_str() == GRANT);
    let plain: Vec<&String> = privileges
        .iter()
        .copied()
        .filter(|privilege| privilege.as_str() != GRANT)
        .collect();
    let (list, suffix) = match (plain.is_empty(), option) {
        (true, _) => ("USAGE".to_owned(), " WITH GRANT OPTION"),
        (false, true) => (listed(&plain), " WITH GRANT OPTION"),
        (false, false) => (listed(&plain), ""),
    };
    plan.add(
        format!("GRANT {list} ON {} TO {account}{suffix}", target.sql()),
        Effect::Add,
        "grant",
        Text::new()
            .name(listed(privileges))
            .plain(" on ")
            .name(target.shown()),
    );
}

fn revoke(plan: &mut Plan, account: &str, target: &Target, privileges: &[&String]) {
    plan.add(
        format!(
            "REVOKE {} ON {} FROM {account}",
            listed(privileges),
            target.sql()
        ),
        Effect::Remove,
        "revoke",
        Text::new()
            .name(listed(privileges))
            .plain(" on ")
            .name(target.shown()),
    );
}

fn privileges(plan: &mut Plan, account: &str, current: &Privileges, wanted: &Privileges) {
    for (target, have) in current {
        if !wanted.contains_key(target) {
            revoke(plan, account, target, &have.iter().collect::<Vec<_>>());
        }
    }
    for (target, want) in wanted {
        let empty = std::collections::BTreeSet::new();
        let have = current.get(target).unwrap_or(&empty);
        let extra: Vec<&String> = have.difference(want).collect();
        let missing: Vec<&String> = want.difference(have).collect();
        if !extra.is_empty() {
            revoke(plan, account, target, &extra);
        }
        if !missing.is_empty() {
            grant(plan, account, target, &missing);
        }
    }
}

pub fn run(client: &mut Client, args: &Value, check: bool) -> Result<Outcome> {
    let args: Args = from_value(args)?;
    let wanted = args
        .privileges
        .as_deref()
        .map(grants::wanted)
        .transpose()
        .map_err(ember_module::Error::failed)?;
    let account = format!("{}@{}", client.quote(&args.name), client.quote(&args.host));
    let rows = client.query(&format!(
        "SELECT plugin, authentication_string FROM mysql.user WHERE User = {} AND Host = {}",
        client.quote(&args.name),
        client.quote(&args.host)
    ))?;
    let current = rows.first().map(|row| {
        (
            row.first().and_then(text).unwrap_or_default(),
            row.get(1).cloned().flatten().unwrap_or_default(),
        )
    });
    let shown = || {
        Text::new()
            .plain("user ")
            .name(format!("{}@{}", args.name, args.host))
    };
    let password = args.plugin_auth_string.as_deref();
    let mut plan = Plan::default();
    let mut granted = Privileges::new();
    match (&args.state, current) {
        (State::Absent, None) => {}
        (State::Absent, Some(_)) => plan.add(
            format!("DROP USER {account}"),
            Effect::Remove,
            "drop",
            shown(),
        ),
        (State::Present, None) => {
            let identity = args
                .plugin
                .as_deref()
                .map(|plugin| identified(plugin, password, client))
                .unwrap_or_default();
            plan.add_secret(
                format!("CREATE USER {account}{identity}"),
                Effect::Add,
                "create",
                shown(),
            );
        }
        (State::Present, Some((plugin, stored))) => {
            if let Some(wanted_plugin) = &args.plugin {
                let verb = if *wanted_plugin != plugin {
                    Some("change the login of")
                } else {
                    match password.map(|password| password::matches(&plugin, &stored, password)) {
                        None | Some(Matches::Yes) => None,
                        Some(Matches::No | Matches::Unknown) => Some("change the password of"),
                    }
                };
                if let Some(verb) = verb {
                    plan.add_secret(
                        format!(
                            "ALTER USER {account}{}",
                            identified(wanted_plugin, password, client)
                        ),
                        Effect::Update,
                        verb,
                        shown(),
                    );
                }
            }
            if wanted.is_some() {
                let lines: Vec<String> = client
                    .query(&format!("SHOW GRANTS FOR {account}"))?
                    .iter()
                    .filter_map(|row| row.first().and_then(text))
                    .collect();
                granted = grants::current(&lines);
            }
        }
    }
    if let (State::Present, Some(wanted)) = (&args.state, &wanted) {
        privileges(&mut plan, &account, &granted, wanted);
    }
    plan.apply(
        client,
        check,
        Outcome::unchanged()
            .with("user", args.name.clone())
            .with("host", args.host.clone()),
    )
}
