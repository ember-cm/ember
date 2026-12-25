use ember_module::{
    Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value, read, run, write,
};
use serde::Deserialize;

const LOCALE_GEN: &str = "/etc/locale.gen";

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Present,
    Absent,
}

#[derive(Deserialize)]
struct Args {
    name: String,
    state: State,
}

fn normalized(name: &str) -> String {
    name.to_lowercase().replace('-', "")
}

fn generated(name: &str) -> Result<bool> {
    let ran = run(&["locale", "-a"], None)?;
    if ran.code != 0 {
        return Err(Error::failed(format!(
            "`locale -a` failed with exit code {}",
            ran.code
        )));
    }
    let wanted = normalized(name);
    Ok(String::from_utf8_lossy(&ran.stdout)
        .lines()
        .any(|line| normalized(line.trim()) == wanted))
}

fn entry(line: &str) -> Option<(bool, &str)> {
    let trimmed = line.trim_start();
    let (active, rest) = match trimmed.strip_prefix('#') {
        Some(rest) => (false, rest.trim_start()),
        None => (true, trimmed),
    };
    let mut words = rest.split_whitespace();
    let name = words.next()?;
    let charset = words.next()?;
    (words.next().is_none() && !charset.is_empty()).then_some((active, name))
}

fn toggled(content: &str, name: &str, on: bool) -> Option<(String, bool)> {
    let mut found = false;
    let mut changed = false;
    let lines: Vec<String> = content
        .lines()
        .map(|line| match entry(line) {
            Some((active, listed)) if listed == name => {
                found = true;
                if active == on {
                    return line.to_owned();
                }
                changed = true;
                let bare = line.trim_start().trim_start_matches('#').trim_start();
                if on {
                    bare.to_owned()
                } else {
                    format!("# {bare}")
                }
            }
            _ => line.to_owned(),
        })
        .collect();
    if !found {
        return None;
    }
    let mut text = lines.join("\n");
    text.push('\n');
    Some((text, changed))
}

struct Locale;

impl Package for Locale {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return vec![Problem::new(
                "name",
                "`name` must be a locale such as `en_US.UTF-8`",
            )];
        }
        Vec::new()
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        if module != "generate" {
            return Err(Error::failed(format!(
                "the locale package has no module `{module}`"
            )));
        }
        let args: Args = from_value(args)?;
        let present = args.state == State::Present;
        let content = read(LOCALE_GEN)?.ok_or_else(|| {
            Error::failed(format!(
                "`{LOCALE_GEN}` is missing; install the locales package first"
            ))
        })?;
        let content = String::from_utf8_lossy(&content).into_owned();
        let toggled = toggled(&content, &args.name, present);
        let (after, edited) = match toggled {
            Some(found) => found,
            None if present => {
                return Err(Error::failed(format!(
                    "`{}` is not listed in `{LOCALE_GEN}`, so it cannot be generated",
                    args.name
                )));
            }
            None => return Ok(Outcome::unchanged()),
        };
        let exists = generated(&args.name)?;
        if !edited && exists == present {
            return Ok(Outcome::unchanged());
        }
        if !check {
            if edited {
                write(LOCALE_GEN, after.as_bytes(), None)?;
            }
            let ran = run(&["locale-gen"], None)?;
            if ran.code != 0 {
                return Err(Error::failed(format!(
                    "`locale-gen` failed with exit code {}: {}",
                    ran.code,
                    String::from_utf8_lossy(&ran.stderr).trim()
                )));
            }
        }
        let shown = Text::new().plain("the locale ").name(&args.name);
        Ok(if present {
            Outcome::unchanged().change(Effect::Add, "generate", shown)
        } else {
            Outcome::unchanged().change(Effect::Remove, "remove", shown)
        })
    }
}

ember_module::package!(Locale);

#[cfg(test)]
mod tests {
    use super::{normalized, toggled};

    const GEN: &str =
        "# This file lists locales\n# de_DE.UTF-8 UTF-8\n#  en_US.UTF-8 UTF-8\nen_GB.UTF-8 UTF-8\n";

    #[test]
    fn locales_are_switched_on_and_off_in_locale_gen() {
        let (on, changed) = toggled(GEN, "en_US.UTF-8", true).unwrap();
        assert!(changed);
        assert_eq!(on, GEN.replace("#  en_US.UTF-8 UTF-8", "en_US.UTF-8 UTF-8"));
        assert!(!toggled(&on, "en_US.UTF-8", true).unwrap().1);
        let (off, changed) = toggled(GEN, "en_GB.UTF-8", false).unwrap();
        assert!(changed);
        assert!(off.contains("\n# en_GB.UTF-8 UTF-8\n"));
        assert!(toggled(GEN, "fr_FR.UTF-8", true).is_none());
        assert!(toggled(GEN, "This", true).is_none());
    }

    #[test]
    fn names_compare_like_locale_lists_them() {
        assert_eq!(normalized("en_US.UTF-8"), normalized("en_US.utf8"));
    }
}
