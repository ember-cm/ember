use ember_module::{
    Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value, run,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Args {
    name: String,
    question: String,
    vtype: String,
    unseen: bool,
}

fn word(value: &Value) -> Option<String> {
    match value {
        Value::Text(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Int(number) => Some(number.to_string()),
        Value::Float(number) => Some(number.to_string()),
        Value::List(items) => items
            .iter()
            .map(word)
            .collect::<Option<Vec<_>>>()
            .map(|items| items.join(", ")),
        _ => None,
    }
}

fn wanted(args: &Args, value: &Value) -> Result<String> {
    let value = word(value)
        .ok_or_else(|| Error::failed("`value` must be text, a number, true or false, or a list"))?;
    Ok(if args.vtype == "boolean" {
        match value.to_lowercase().as_str() {
            "true" | "yes" => "true".to_owned(),
            "false" | "no" => "false".to_owned(),
            _ => value,
        }
    } else {
        value
    })
}

fn same(vtype: &str, current: &str, wanted: &str) -> bool {
    if vtype == "multiselect" {
        let sorted = |text: &str| {
            let mut items: Vec<String> = text
                .split(',')
                .map(|item| item.trim().to_owned())
                .filter(|item| !item.is_empty())
                .collect();
            items.sort();
            items
        };
        return sorted(current) == sorted(wanted);
    }
    current == wanted
}

fn current(args: &Args) -> Result<Option<String>> {
    let ask = format!("GET {}\n", args.question);
    let ran = run(&["debconf-communicate", &args.name], Some(ask.as_bytes()))?;
    let answer = String::from_utf8_lossy(&ran.stdout);
    let line = answer.lines().next().unwrap_or_default();
    match line.split_once(' ') {
        Some(("0", value)) => Ok(Some(value.to_owned())),
        None if line == "0" => Ok(Some(String::new())),
        Some(("10", _)) => Ok(None),
        _ => Err(Error::failed(format!(
            "`debconf-communicate {}` answered `{line}`",
            args.name
        ))),
    }
}

struct Debconf;

impl Package for Debconf {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        let mut problems = Vec::new();
        for key in ["name", "question"] {
            let found = args.get(key).and_then(Value::as_str).unwrap_or_default();
            if found.is_empty() || found.contains(char::is_whitespace) {
                problems.push(Problem::new(key, format!("`{key}` must be one word")));
            }
        }
        if args
            .get("value")
            .and_then(Value::as_str)
            .is_some_and(|value| value.contains('\n'))
        {
            problems.push(Problem::new("value", "`value` must be one line"));
        }
        problems
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        if module != "selection" {
            return Err(Error::failed(format!(
                "the debconf package has no module `{module}`"
            )));
        }
        let given = args.get("value").cloned().unwrap_or(Value::Null);
        let args: Args = from_value(args)?;
        let value = wanted(&args, &given)?;
        let found = current(&args)?;
        if found
            .as_deref()
            .is_some_and(|found| same(&args.vtype, found, &value))
        {
            return Ok(Outcome::unchanged());
        }
        if !check {
            let line = format!("{} {} {} {value}\n", args.name, args.question, args.vtype);
            let mut argv = vec!["debconf-set-selections"];
            if args.unseen {
                argv.push("-u");
            }
            let ran = run(&argv, Some(line.as_bytes()))?;
            if ran.code != 0 {
                return Err(Error::failed(format!(
                    "`debconf-set-selections` failed with exit code {}: {}",
                    ran.code,
                    String::from_utf8_lossy(&ran.stderr).trim()
                )));
            }
        }
        let effect = if found.is_some() {
            Effect::Update
        } else {
            Effect::Add
        };
        Ok(Outcome::unchanged().change(
            effect,
            "set",
            Text::new()
                .name(&args.question)
                .plain(" for ")
                .name(&args.name),
        ))
    }
}

ember_module::package!(Debconf);

#[cfg(test)]
mod tests {
    use super::{Args, Value, same, wanted};

    fn wanted_as(vtype: &str, value: Value) -> String {
        let args = Args {
            name: "tzdata".to_owned(),
            question: "tzdata/Areas".to_owned(),
            vtype: vtype.to_owned(),
            unseen: false,
        };
        wanted(&args, &value).unwrap()
    }

    #[test]
    fn values_are_written_the_way_debconf_keeps_them() {
        assert_eq!(wanted_as("boolean", Value::Bool(true)), "true");
        assert_eq!(wanted_as("boolean", Value::Text("No".to_owned())), "false");
        assert_eq!(
            wanted_as(
                "multiselect",
                Value::List(vec![
                    Value::Text("en_US.UTF-8".to_owned()),
                    Value::Text("de_DE.UTF-8".to_owned())
                ])
            ),
            "en_US.UTF-8, de_DE.UTF-8"
        );
        assert!(same(
            "multiselect",
            "de_DE.UTF-8, en_US.UTF-8",
            "en_US.UTF-8, de_DE.UTF-8"
        ));
        assert!(!same("string", "a, b", "b, a"));
    }
}
