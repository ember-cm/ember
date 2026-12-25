use ember_module::{
    Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value, read, run,
};
use serde::Deserialize;

const CONF: &str = "/etc/ufw/ufw.conf";
const DEFAULTS: &str = "/etc/default/ufw";
const UNCHANGED: [&str; 3] = [
    "Skipping adding existing rule",
    "Skipping inserting existing rule",
    "Could not delete non-existent rule",
];

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Present,
    Absent,
}

#[derive(Deserialize)]
struct Rule {
    rule: String,
    direction: String,
    port: Option<String>,
    proto: String,
    from: String,
    to: String,
    interface: Option<String>,
    comment: Option<String>,
    state: State,
}

#[derive(Deserialize)]
struct Firewall {
    state: Option<String>,
    incoming: Option<String>,
    outgoing: Option<String>,
    routed: Option<String>,
    logging: Option<String>,
}

fn rule_argv(rule: &Rule, check: bool) -> Vec<String> {
    let mut argv = vec!["ufw".to_owned()];
    if check {
        argv.push("--dry-run".to_owned());
    }
    if rule.state == State::Absent {
        argv.push("delete".to_owned());
    }
    argv.push(rule.rule.clone());
    argv.push(rule.direction.clone());
    if let Some(interface) = &rule.interface {
        argv.extend(["on".to_owned(), interface.clone()]);
    }
    if rule.proto != "any" {
        argv.extend(["proto".to_owned(), rule.proto.clone()]);
    }
    argv.extend(["from".to_owned(), rule.from.clone()]);
    argv.extend(["to".to_owned(), rule.to.clone()]);
    if let Some(port) = &rule.port {
        argv.extend(["port".to_owned(), port.clone()]);
    }
    if let Some(comment) = &rule.comment {
        argv.extend(["comment".to_owned(), comment.clone()]);
    }
    argv
}

fn ufw(argv: &[String]) -> Result<String> {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let ran = run(&words, None)?;
    let stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
    if ran.code != 0 {
        let stderr = String::from_utf8_lossy(&ran.stderr);
        let reason = stderr
            .lines()
            .chain(stdout.lines())
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default();
        return Err(Error::failed(format!(
            "`{}` failed with exit code {}: {}",
            argv.join(" "),
            ran.code,
            reason.trim()
        )));
    }
    Ok(stdout)
}

fn applied(output: &str) -> bool {
    output
        .lines()
        .map(str::trim)
        .any(|line| !line.is_empty() && !UNCHANGED.iter().any(|kept| line.starts_with(kept)))
}

fn shown(rule: &Rule) -> Text {
    let mut text = format!("{} {}", rule.rule, rule.direction);
    if let Some(port) = &rule.port {
        text.push_str(&format!(" port {port}"));
    }
    if rule.proto != "any" {
        text.push_str(&format!("/{}", rule.proto));
    }
    text.push_str(&format!(" from {} to {}", rule.from, rule.to));
    if let Some(interface) = &rule.interface {
        text.push_str(&format!(" on {interface}"));
    }
    Text::new().plain("the firewall rule ").name(text)
}

fn setting(file: &str, key: &str) -> Option<String> {
    file.lines().find_map(|line| {
        let value = line.trim().strip_prefix(key)?.strip_prefix('=')?;
        Some(value.trim().trim_matches('"').to_owned())
    })
}

fn policy(value: Option<String>) -> Option<String> {
    Some(
        match value?.as_str() {
            "ACCEPT" => "allow",
            "DROP" => "deny",
            "REJECT" => "reject",
            other => return Some(other.to_lowercase()),
        }
        .to_owned(),
    )
}

fn text_of(path: &str) -> Result<String> {
    let Some(bytes) = read(path)? else {
        return Err(Error::failed(format!(
            "`{path}` does not exist; is ufw installed?"
        )));
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn firewall(args: &Firewall, check: bool) -> Result<Outcome> {
    let conf = text_of(CONF)?;
    let defaults = text_of(DEFAULTS)?;
    let mut outcome = Outcome::unchanged();
    let policies = [
        ("incoming", &args.incoming, "DEFAULT_INPUT_POLICY"),
        ("outgoing", &args.outgoing, "DEFAULT_OUTPUT_POLICY"),
        ("routed", &args.routed, "DEFAULT_FORWARD_POLICY"),
    ];
    for (direction, wanted, key) in policies {
        let Some(wanted) = wanted else {
            continue;
        };
        if policy(setting(&defaults, key)).as_deref() == Some(wanted.as_str()) {
            continue;
        }
        if !check {
            ufw(&["ufw", "default", wanted, direction].map(str::to_owned))?;
        }
        outcome = outcome.change(
            Effect::Update,
            "set",
            Text::new()
                .plain(format!("the default for {direction} traffic to "))
                .name(wanted),
        );
    }
    if let Some(wanted) = &args.logging {
        let current = setting(&conf, "LOGLEVEL").unwrap_or_else(|| "low".to_owned());
        if current != *wanted {
            if !check {
                ufw(&["ufw", "logging", wanted].map(str::to_owned))?;
            }
            outcome = outcome.change(
                Effect::Update,
                "set",
                Text::new().plain("logging to ").name(wanted),
            );
        }
    }
    let enabled = setting(&conf, "ENABLED").as_deref() == Some("yes");
    match (args.state.as_deref(), enabled) {
        (Some("enabled"), false) => {
            if !check {
                ufw(&["ufw", "--force", "enable"].map(str::to_owned))?;
            }
            outcome = outcome.change(Effect::Add, "turn on", Text::new().plain("the firewall"));
        }
        (Some("disabled"), true) => {
            if !check {
                ufw(&["ufw", "disable"].map(str::to_owned))?;
            }
            outcome = outcome.change(
                Effect::Remove,
                "turn off",
                Text::new().plain("the firewall"),
            );
        }
        _ => {}
    }
    Ok(outcome)
}

fn one_line(args: &Value, name: &str, problems: &mut Vec<Problem>) {
    if args
        .get(name)
        .and_then(Value::as_str)
        .is_some_and(|text| text.contains(['\n', '\'']) || text.is_empty())
    {
        problems.push(Problem::new(
            name,
            format!("`{name}` must be one line of text without `'`"),
        ));
    }
}

struct Ufw;

impl Package for Ufw {
    fn validate(module: &str, args: &Value) -> Vec<Problem> {
        let mut problems = Vec::new();
        match module {
            "rule" => {
                for name in ["port", "from", "to", "interface", "comment"] {
                    one_line(args, name, &mut problems);
                }
                let port = args.get("port").and_then(Value::as_str).unwrap_or_default();
                let any = args.get("proto").and_then(Value::as_str) == Some("any");
                if any && port.contains([':', ',']) {
                    problems.push(
                        Problem::new("proto", "a port range or list needs `proto`")
                            .hint("add `proto: tcp` or `proto: udp`"),
                    );
                }
            }
            "firewall" => {
                let given = ["state", "incoming", "outgoing", "routed", "logging"]
                    .iter()
                    .any(|name| args.get(name).is_some_and(|value| *value != Value::Null));
                if !given {
                    problems.push(Problem::new(
                        "state",
                        "`ufw.firewall` needs `state`, a default policy or `logging`",
                    ));
                }
            }
            _ => {}
        }
        problems
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        match module {
            "rule" => {
                let rule: Rule = from_value(args)?;
                let output = ufw(&rule_argv(&rule, check))?;
                if !applied(&output) {
                    return Ok(Outcome::unchanged());
                }
                let (effect, verb) = match rule.state {
                    State::Present => (Effect::Add, "add"),
                    State::Absent => (Effect::Remove, "delete"),
                };
                Ok(Outcome::unchanged().change(effect, verb, shown(&rule)))
            }
            "firewall" => firewall(&from_value(args)?, check),
            other => Err(Error::failed(format!(
                "the ufw package has no module `{other}`"
            ))),
        }
    }
}

ember_module::package!(Ufw);

#[cfg(test)]
mod tests {
    use super::{Rule, State, applied, policy, rule_argv, setting};

    fn rule() -> Rule {
        Rule {
            rule: "allow".to_owned(),
            direction: "in".to_owned(),
            port: Some("22".to_owned()),
            proto: "tcp".to_owned(),
            from: "10.0.0.0/8".to_owned(),
            to: "any".to_owned(),
            interface: None,
            comment: Some("ssh".to_owned()),
            state: State::Present,
        }
    }

    #[test]
    fn rules_become_ufw_commands() {
        assert_eq!(
            rule_argv(&rule(), true).join(" "),
            "ufw --dry-run allow in proto tcp from 10.0.0.0/8 to any port 22 comment ssh"
        );
        let gone = Rule {
            state: State::Absent,
            comment: None,
            interface: Some("eth0".to_owned()),
            ..rule()
        };
        assert_eq!(
            rule_argv(&gone, false).join(" "),
            "ufw delete allow in on eth0 proto tcp from 10.0.0.0/8 to any port 22"
        );
    }

    #[test]
    fn skipped_rules_are_unchanged() {
        assert!(!applied(
            "Skipping adding existing rule\nSkipping adding existing rule (v6)\n"
        ));
        assert!(!applied("Could not delete non-existent rule\n"));
        assert!(applied("Rule added\nRule added (v6)\n"));
        assert!(applied("Rules updated\n"));
    }

    #[test]
    fn settings_and_policies_are_read() {
        let defaults =
            "IPV6=yes\nDEFAULT_INPUT_POLICY=\"DROP\"\nDEFAULT_OUTPUT_POLICY=\"ACCEPT\"\n";
        assert_eq!(
            policy(setting(defaults, "DEFAULT_INPUT_POLICY")).as_deref(),
            Some("deny")
        );
        assert_eq!(
            policy(setting(defaults, "DEFAULT_OUTPUT_POLICY")).as_deref(),
            Some("allow")
        );
        assert_eq!(
            setting("ENABLED=no\nLOGLEVEL=low\n", "LOGLEVEL").as_deref(),
            Some("low")
        );
    }
}
