use ember_model::{Error, Node, Value};
use ember_protocol::{Change, Text};
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::copy::ownership;
use crate::file::Overlay;
use crate::textfile::{Target, joined, rewrite};
use crate::{Outcome, Stop};

pub const NAME: &str = "ini_file";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub path: String,
    pub section: Option<String>,
    pub option: Option<String>,
    pub value: Option<String>,
    pub present: bool,
    pub exclusive: bool,
    pub spaces: bool,
    pub create: bool,
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
}

fn flag(entries: &ember_model::Map, key: &str, default: bool) -> Result<bool, Error> {
    match entries.get(key) {
        None => Ok(default),
        Some(Node {
            value: Value::Bool(flag),
            ..
        }) => Ok(*flag),
        Some(node) => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be true or false"),
        )),
    }
}

fn scalar(node: &Node, key: &str) -> Result<String, Error> {
    match &node.value {
        Value::Str(found) => Ok(found.clone()),
        Value::Int(number) => Ok(number.to_string()),
        Value::Float(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be a single value"),
        )),
    }
}

fn single_line(node: &Node, key: &str) -> Result<String, Error> {
    let found = scalar(node, key)?;
    if found.contains('\n') {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be one line"),
        ));
    }
    Ok(found)
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    if let Value::Map(entries) = &node.value {
        for (key, hint) in [
            ("backup", "keep earlier versions in version control instead"),
            (
                "values",
                "`values` is not supported yet; set one value per option",
            ),
            (
                "modify_inactive_option",
                "commented-out options are left alone",
            ),
        ] {
            if let Some(value) = entries.get(key) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{NAME}` has no argument `{key}`"),
                )
                .hint(hint));
            }
        }
    }
    let entries = fields(
        NAME,
        node,
        &[
            "path",
            "section",
            "option",
            "value",
            "state",
            "exclusive",
            "allow_no_value",
            "no_extra_spaces",
            "create",
            "mode",
            "owner",
            "group",
        ],
    )?;
    let path_node = entries
        .get("path")
        .ok_or_else(|| Error::new(node.origin.clone(), format!("`{NAME}` needs `path`")))?;
    let path = text(path_node, "path")?;
    if !path.starts_with('/') {
        return Err(Error::new(
            path_node.origin.clone(),
            format!("`path` must be absolute, not `{path}`"),
        ));
    }
    let present = match entries.get("state") {
        None => true,
        Some(state) => match text(state, "state")?.as_str() {
            "present" => true,
            "absent" => false,
            other => {
                return Err(Error::new(
                    state.origin.clone(),
                    format!("`state` cannot be `{other}`"),
                )
                .hint("it is one of present, absent"));
            }
        },
    };
    let section = match entries.get("section") {
        None
        | Some(Node {
            value: Value::Null, ..
        }) => None,
        Some(found) => Some(single_line(found, "section")?),
    };
    let option = entries
        .get("option")
        .map(|found| single_line(found, "option"))
        .transpose()?;
    let value = entries
        .get("value")
        .map(|found| single_line(found, "value"))
        .transpose()?;
    if option
        .as_deref()
        .is_some_and(|found| found.trim().is_empty() || found.contains('='))
    {
        return Err(Error::new(
            node.origin.clone(),
            "`option` must be a name without `=`",
        ));
    }
    if option.is_none() && value.is_some() {
        return Err(Error::new(node.origin.clone(), "`value` needs `option`"));
    }
    if option.is_none() && section.is_none() {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{NAME}` needs `section` or `option`"),
        ));
    }
    if present && option.is_some() && value.is_none() && !flag(entries, "allow_no_value", false)? {
        return Err(
            Error::new(node.origin.clone(), format!("`{NAME}` needs `value`"))
                .hint("set `allow_no_value: true` for an option without a value"),
        );
    }
    let owned = ownership(entries, &path, path_node, node)?;
    Ok(Args {
        path,
        section,
        option,
        value,
        present,
        exclusive: flag(entries, "exclusive", true)?,
        spaces: !flag(entries, "no_extra_spaces", false)?,
        create: flag(entries, "create", true)?,
        mode: owned.mode,
        owner: owned.owner,
        group: owned.group,
    })
}

fn header(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .map(str::trim)
}

fn setting<'a>(line: &'a str, option: &str) -> Option<Option<&'a str>> {
    let rest = line.trim_start().strip_prefix(option)?;
    let rest = rest.trim_start();
    if rest.is_empty() {
        return Some(None);
    }
    rest.strip_prefix('=').map(|value| Some(value.trim()))
}

fn bounds(lines: &[&str], section: Option<&str>) -> Option<(usize, usize)> {
    let start = match section {
        None => 0,
        Some(name) => lines.iter().position(|line| header(line) == Some(name))? + 1,
    };
    let end = lines
        .iter()
        .skip(start)
        .position(|line| header(line).is_some())
        .map_or(lines.len(), |offset| start + offset);
    Some((start, end))
}

pub(crate) enum Edit {
    Set,
    Added,
    Removed,
    RemovedSection,
}

pub(crate) fn edit(content: &str, args: &Args) -> Option<(String, Edit)> {
    let mut lines: Vec<String> = content.lines().map(str::to_owned).collect();
    let section = args.section.as_deref();
    let found = bounds(
        &lines.iter().map(String::as_str).collect::<Vec<_>>(),
        section,
    );
    let Some(option) = args.option.as_deref() else {
        return match (found, args.present) {
            (Some(_), true) | (None, false) => None,
            (None, true) => {
                lines.push(format!("[{}]", section.unwrap_or_default()));
                Some((join(&lines), Edit::Added))
            }
            (Some((start, end)), false) => {
                lines.drain(start.saturating_sub(1)..end);
                Some((join(&lines), Edit::RemovedSection))
            }
        };
    };
    let line = match (&args.value, args.spaces) {
        (None, _) => option.to_owned(),
        (Some(value), true) => format!("{option} = {value}"),
        (Some(value), false) => format!("{option}={value}"),
    };
    let Some((start, end)) = found else {
        if !args.present {
            return None;
        }
        if let Some(name) = section {
            lines.push(format!("[{name}]"));
        }
        lines.push(line);
        return Some((join(&lines), Edit::Added));
    };
    let matching: Vec<usize> = (start..end)
        .filter(|at| {
            lines
                .get(*at)
                .and_then(|found| setting(found, option))
                .is_some_and(|value| {
                    args.present || args.value.is_none() || value == args.value.as_deref()
                })
        })
        .collect();
    if !args.present {
        if matching.is_empty() {
            return None;
        }
        for at in matching.iter().rev() {
            lines.remove(*at);
        }
        return Some((join(&lines), Edit::Removed));
    }
    let Some((&first, others)) = matching.split_first() else {
        let at = (start..end)
            .rev()
            .find(|at| lines.get(*at).is_some_and(|found| !found.trim().is_empty()))
            .map_or(start, |at| at + 1);
        lines.insert(at, line);
        return Some((join(&lines), Edit::Added));
    };
    let current = lines
        .get(first)
        .and_then(|found| setting(found, option))
        .flatten();
    let same = current == args.value.as_deref();
    let extra = if args.exclusive { others } else { &[] };
    if same && extra.is_empty() {
        return None;
    }
    for at in extra.iter().rev() {
        lines.remove(*at);
    }
    if !same && let Some(slot) = lines.get_mut(first) {
        *slot = line;
    }
    Some((join(&lines), Edit::Set))
}

fn join(lines: &[String]) -> String {
    joined(lines.iter().map(String::as_str))
}

pub(crate) fn run(args: &Args, overlay: Option<&mut Overlay>) -> Result<Outcome, Stop> {
    let target = Target {
        path: &args.path,
        create: args.create,
        mode: args.mode,
        owner: args.owner.as_deref(),
        group: args.group.as_deref(),
    };
    rewrite(&target, overlay, |before, exists| {
        let Some((after, done)) = edit(before, args) else {
            return Ok(None);
        };
        let shown = &args.path;
        let place = |text: Text| match &args.section {
            Some(section) => text.plain(" in ").name(format!("[{section}]")),
            None => text,
        };
        let section = |text: Text| {
            text.plain("section ")
                .name(format!("[{}]", args.section.as_deref().unwrap_or_default()))
        };
        let option = args.option.as_deref().unwrap_or_default();
        let change = match done {
            _ if !exists => Change::add("create", Text::new().path(shown)),
            Edit::Set => Change::update(
                "set",
                place(Text::new().name(option)).plain(" of ").path(shown),
            ),
            Edit::Added if args.option.is_none() => {
                Change::add("add", section(Text::new()).plain(" to ").path(shown))
            }
            Edit::Added => Change::add(
                "add",
                place(Text::new().name(option)).plain(" to ").path(shown),
            ),
            Edit::Removed => Change::remove(
                "remove",
                place(Text::new().name(option)).plain(" from ").path(shown),
            ),
            Edit::RemovedSection => {
                Change::remove("remove", section(Text::new()).plain(" from ").path(shown))
            }
        };
        Ok(Some((after, change)))
    })
}

#[cfg(test)]
mod tests {
    use super::{Args, from_node, run};

    fn parse(yaml: &str) -> Result<Args, String> {
        from_node(&ember_yaml::load(yaml, "t.yml").unwrap()).map_err(|error| error.to_string())
    }

    fn edited(content: &str, yaml: &str) -> Option<String> {
        let args = parse(&format!("path: /x\n{yaml}")).unwrap();
        super::edit(content, &args).map(|(after, _)| after)
    }

    const CONF: &str = "top = 1\n[mysqld]\nport = 3306\nbind=0.0.0.0\n\n[client]\nport = 3306\n";

    #[test]
    fn options_are_set_added_and_removed_within_their_section() {
        assert_eq!(
            edited(CONF, "section: mysqld\noption: port\nvalue: 3307\n").unwrap(),
            CONF.replacen("port = 3306", "port = 3307", 1)
        );
        assert_eq!(
            edited(CONF, "section: mysqld\noption: bind\nvalue: 0.0.0.0\n"),
            None
        );
        assert_eq!(
            edited(CONF, "section: mysqld\noption: user\nvalue: mysql\n").unwrap(),
            CONF.replace("bind=0.0.0.0\n", "bind=0.0.0.0\nuser = mysql\n")
        );
        assert_eq!(
            edited(CONF, "option: top\nvalue: 2\nno_extra_spaces: true\n").unwrap(),
            CONF.replace("top = 1", "top=2")
        );
        assert_eq!(
            edited(CONF, "section: new\noption: a\nvalue: b\n").unwrap(),
            format!("{CONF}[new]\na = b\n")
        );
        assert_eq!(
            edited(CONF, "section: client\noption: port\nstate: absent\n").unwrap(),
            CONF.replace("[client]\nport = 3306\n", "[client]\n")
        );
        assert_eq!(
            edited(
                CONF,
                "section: client\noption: port\nvalue: 1\nstate: absent\n"
            ),
            None
        );
        assert_eq!(
            edited(CONF, "section: client\nstate: absent\n").unwrap(),
            "top = 1\n[mysqld]\nport = 3306\nbind=0.0.0.0\n\n"
        );
        assert_eq!(edited(CONF, "section: client\n"), None);
        assert_eq!(
            edited(CONF, "section: other\n").unwrap(),
            format!("{CONF}[other]\n")
        );
        assert_eq!(
            edited(
                CONF,
                "section: mysqld\noption: skip-name-resolve\nallow_no_value: true\n"
            )
            .unwrap(),
            CONF.replace("bind=0.0.0.0\n", "bind=0.0.0.0\nskip-name-resolve\n")
        );
    }

    #[test]
    fn repeated_options_collapse_unless_not_exclusive() {
        let repeated = "[a]\nx = 1\nx = 2\n";
        assert_eq!(
            edited(repeated, "section: a\noption: x\nvalue: 1\n").unwrap(),
            "[a]\nx = 1\n"
        );
        assert_eq!(
            edited(
                repeated,
                "section: a\noption: x\nvalue: 1\nexclusive: false\n"
            ),
            None
        );
        assert_eq!(
            edited(repeated, "section: a\noption: x\nvalue: 3\n").unwrap(),
            "[a]\nx = 3\n"
        );
    }

    #[test]
    fn files_are_created_and_change_only_when_needed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my.cnf");
        let args = parse(&format!(
            "path: {}\nsection: mysqld\noption: port\nvalue: 3306\n",
            path.display()
        ))
        .unwrap();
        let mut overlay = crate::file::Overlay::default();
        let checked = run(&args, Some(&mut overlay)).unwrap();
        assert_eq!(checked.changes, [format!("create {}", path.display())]);
        assert!(!path.exists());
        assert!(run(&args, None).unwrap().changed);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[mysqld]\nport = 3306\n"
        );
        assert!(!run(&args, None).unwrap().changed);
    }

    #[test]
    fn reads_arguments() {
        for (yaml, message) in [
            ("path: etc/x\nsection: a\n", "must be absolute"),
            ("path: /etc/x\n", "needs `section` or `option`"),
            ("path: /etc/x\nsection: a\noption: b\n", "needs `value`"),
            (
                "path: /etc/x\nsection: a\nvalue: b\n",
                "`value` needs `option`",
            ),
            ("path: /etc/x\noption: 'a=b'\nvalue: c\n", "without `=`"),
            (
                "path: /etc/x\nsection: a\noption: b\nvalues: [c]\n",
                "has no argument `values`",
            ),
            (
                "path: /etc/x\nsection: a\noption: b\nvalue: [c]\n",
                "must be a single value",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }
}
