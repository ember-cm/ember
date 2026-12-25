use ember_model::{Error, Node, Value};
use ember_protocol::{Change, Text};
use regex_lite::Regex;
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::copy::ownership;
use crate::file::Overlay;
use crate::textfile::{Target, joined, rewrite};
use crate::{Outcome, Stop};

pub const NAME: &str = "lineinfile";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Matcher {
    Pattern(String),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    End,
    Start,
    After(String),
    Before(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub path: String,
    pub line: Option<String>,
    pub matcher: Option<Matcher>,
    pub present: bool,
    pub backrefs: bool,
    pub place: Place,
    pub first: bool,
    pub create: bool,
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
}

fn flag(entries: &ember_model::Map, key: &str) -> Result<bool, Error> {
    match entries.get(key) {
        None => Ok(false),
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

fn pattern(node: &Node, key: &str) -> Result<String, Error> {
    let found = text(node, key)?;
    Regex::new(&found).map_err(|error| {
        Error::new(
            node.origin.clone(),
            format!("`{key}` is not a valid regular expression: {error}"),
        )
    })?;
    Ok(found)
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    if let Value::Map(entries) = &node.value {
        for (key, hint) in [
            ("backup", "keep earlier versions in version control instead"),
            ("validate", "`validate` is not supported yet for lines"),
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
            "line",
            "regexp",
            "search_string",
            "state",
            "backrefs",
            "insertafter",
            "insertbefore",
            "firstmatch",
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
    let line = match entries.get("line") {
        None => None,
        Some(value) => {
            let found = text(value, "line")?;
            if found.contains('\n') {
                return Err(Error::new(value.origin.clone(), "`line` must be one line")
                    .hint("use `blockinfile` for several lines"));
            }
            Some(found)
        }
    };
    let matcher = match (entries.get("regexp"), entries.get("search_string")) {
        (Some(_), Some(other)) => {
            return Err(Error::new(
                other.origin.clone(),
                "give `regexp` or `search_string`, not both",
            ));
        }
        (Some(regexp), None) => Some(Matcher::Pattern(pattern(regexp, "regexp")?)),
        (None, Some(search)) => Some(Matcher::Text(text(search, "search_string")?)),
        (None, None) => None,
    };
    let backrefs = flag(entries, "backrefs")?;
    if backrefs && !matches!(matcher, Some(Matcher::Pattern(_))) {
        return Err(Error::new(node.origin.clone(), "`backrefs` needs `regexp`"));
    }
    if present && line.is_none() {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{NAME}` needs `line`"),
        ));
    }
    if !present && line.is_none() && matcher.is_none() {
        return Err(Error::new(
            node.origin.clone(),
            "`state: absent` needs `line`, `regexp` or `search_string`",
        ));
    }
    let place = match (entries.get("insertafter"), entries.get("insertbefore")) {
        (Some(_), Some(other)) => {
            return Err(Error::new(
                other.origin.clone(),
                "give `insertafter` or `insertbefore`, not both",
            ));
        }
        (Some(after), None) if text(after, "insertafter")? == "EOF" => Place::End,
        (Some(after), None) => Place::After(pattern(after, "insertafter")?),
        (None, Some(before)) if text(before, "insertbefore")? == "BOF" => Place::Start,
        (None, Some(before)) => Place::Before(pattern(before, "insertbefore")?),
        (None, None) => Place::End,
    };
    let owned = ownership(entries, &path, path_node, node)?;
    Ok(Args {
        path,
        line,
        matcher,
        present,
        backrefs,
        place,
        first: flag(entries, "firstmatch")?,
        create: flag(entries, "create")?,
        mode: owned.mode,
        owner: owned.owner,
        group: owned.group,
    })
}

fn compile(pattern: &str) -> Result<Regex, String> {
    Regex::new(pattern)
        .map_err(|error| format!("`{pattern}` is not a valid regular expression: {error}"))
}

fn template(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(next) = chars.next() {
        match next {
            '$' => out.push_str("$$"),
            '\\' if chars.peek().is_some_and(char::is_ascii_digit) => {
                let mut group = String::new();
                while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                    group.push(digit);
                }
                out.push_str(&format!("${{{group}}}"));
            }
            '\\' if chars.peek() == Some(&'g') => {
                let rest: String = chars.clone().collect();
                match rest
                    .strip_prefix("g<")
                    .and_then(|rest| rest.split_once('>'))
                {
                    Some((name, _)) => {
                        out.push_str(&format!("${{{name}}}"));
                        for _ in 0..name.len() + 3 {
                            chars.next();
                        }
                    }
                    None => out.push('\\'),
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn find(lines: &[&str], hits: impl Fn(&str) -> bool, first: bool) -> Option<usize> {
    let mut found = lines.iter().enumerate().filter(|(_, line)| hits(line));
    if first {
        found.next().map(|(at, _)| at)
    } else {
        found.last().map(|(at, _)| at)
    }
}

pub(crate) enum Edit {
    Added,
    Updated,
    Removed(usize),
}

pub(crate) fn edit(content: &str, args: &Args) -> Result<Option<(String, Edit)>, String> {
    let mut lines: Vec<&str> = content.lines().collect();
    let regex = match &args.matcher {
        Some(Matcher::Pattern(pattern)) => Some(compile(pattern)?),
        _ => None,
    };
    let hits = |line: &str| match (&args.matcher, &regex) {
        (Some(Matcher::Text(text)), _) => line.contains(text.as_str()),
        (_, Some(regex)) => regex.is_match(line),
        _ => false,
    };
    let Some(line) = args.line.as_deref().filter(|_| args.present) else {
        let before = lines.len();
        lines.retain(|found| {
            !(hits(found) || args.matcher.is_none() && args.line.as_deref() == Some(*found))
        });
        let removed = before - lines.len();
        return Ok((removed > 0).then(|| (joined(lines), Edit::Removed(removed))));
    };
    let wanted;
    if let Some(at) = find(&lines, hits, args.first) {
        let current = lines.get(at).copied().unwrap_or_default();
        wanted = match (&regex, args.backrefs) {
            (Some(regex), true) => {
                let mut expanded = String::new();
                if let Some(captures) = regex.captures(current) {
                    captures.expand(&template(line), &mut expanded);
                }
                expanded
            }
            _ => line.to_owned(),
        };
        if current == wanted {
            return Ok(None);
        }
        if let Some(slot) = lines.get_mut(at) {
            *slot = &wanted;
        }
        return Ok(Some((joined(lines), Edit::Updated)));
    }
    if args.backrefs || lines.contains(&line) {
        return Ok(None);
    }
    let at = match &args.place {
        Place::End => lines.len(),
        Place::Start => 0,
        Place::After(pattern) => {
            let regex = compile(pattern)?;
            find(&lines, |found| regex.is_match(found), args.first).map_or(lines.len(), |at| at + 1)
        }
        Place::Before(pattern) => {
            let regex = compile(pattern)?;
            find(&lines, |found| regex.is_match(found), args.first).unwrap_or(lines.len())
        }
    };
    lines.insert(at, line);
    Ok(Some((joined(lines), Edit::Added)))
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
        let Some((after, done)) = edit(before, args)? else {
            return Ok(None);
        };
        let shown = &args.path;
        let change = match done {
            _ if !exists => Change::add("create", Text::new().path(shown).plain(" with the line")),
            Edit::Added => Change::add("add", Text::new().plain("a line to ").path(shown)),
            Edit::Updated => Change::update("update", Text::new().plain("a line in ").path(shown)),
            Edit::Removed(1) => {
                Change::remove("remove", Text::new().plain("a line from ").path(shown))
            }
            Edit::Removed(count) => Change::remove(
                "remove",
                Text::new()
                    .plain(format!("{count} lines from "))
                    .path(shown),
            ),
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
        super::edit(content, &args).unwrap().map(|(after, _)| after)
    }

    #[test]
    fn lines_are_replaced_added_and_removed() {
        let conf = "#Port 22\nPermitRootLogin yes\nUsePAM yes\n";
        assert_eq!(
            edited(
                conf,
                "regexp: '^#?PermitRootLogin'\nline: PermitRootLogin no\n"
            )
            .unwrap(),
            "#Port 22\nPermitRootLogin no\nUsePAM yes\n"
        );
        assert_eq!(
            edited(
                conf,
                "regexp: '^PermitRootLogin'\nline: PermitRootLogin yes\n"
            ),
            None
        );
        assert_eq!(edited(conf, "line: UsePAM yes\n"), None);
        assert_eq!(
            edited(conf, "line: X11Forwarding no\n").unwrap(),
            format!("{conf}X11Forwarding no\n")
        );
        assert_eq!(
            edited(conf, "line: Port 2222\ninsertafter: '^#Port'\n").unwrap(),
            "#Port 22\nPort 2222\nPermitRootLogin yes\nUsePAM yes\n"
        );
        assert_eq!(
            edited(conf, "line: Include x\ninsertbefore: BOF\n").unwrap(),
            format!("Include x\n{conf}")
        );
        assert_eq!(
            edited(conf, "line: A\ninsertbefore: '^Use'\n").unwrap(),
            "#Port 22\nPermitRootLogin yes\nA\nUsePAM yes\n"
        );
        assert_eq!(
            edited(
                "a=1\nb=2\na=3\n",
                "search_string: 'a='\nline: a=9\nfirstmatch: true\n"
            )
            .unwrap(),
            "a=9\nb=2\na=3\n"
        );
        assert_eq!(
            edited("a=1\nb=2\na=3\n", "regexp: '^a='\nstate: absent\n").unwrap(),
            "b=2\n"
        );
        assert_eq!(edited("a=1\n", "line: b=1\nstate: absent\n"), None);
        assert_eq!(edited("a=1", "line: a=1\n"), None);
    }

    #[test]
    fn backrefs_fill_in_groups_and_leave_files_without_a_match_alone() {
        let yaml = "regexp: '^(GRUB_CMDLINE=\"[^\"]*)\"$'\nline: '\\1 quiet\" $HOME \\g<1>'\nbackrefs: true\n";
        assert_eq!(
            edited("GRUB_CMDLINE=\"ro\"\n", yaml).unwrap(),
            "GRUB_CMDLINE=\"ro quiet\" $HOME GRUB_CMDLINE=\"ro\n"
        );
        assert_eq!(edited("other\n", yaml), None);
    }

    #[test]
    fn files_change_only_when_a_line_differs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conf");
        let args = parse(&format!("path: {}\nline: a=1\n", path.display())).unwrap();
        assert!(
            run(&args, None)
                .unwrap_err()
                .to_string()
                .contains("set `create: true`")
        );
        std::fs::write(&path, "b=2\n").unwrap();
        let mut overlay = crate::file::Overlay::default();
        let checked = run(&args, Some(&mut overlay)).unwrap();
        assert_eq!(
            checked.changes,
            [format!("add a line to {}", path.display())]
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b=2\n");
        assert!(run(&args, None).unwrap().changed);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b=2\na=1\n");
        assert!(!run(&args, None).unwrap().changed);
    }

    #[test]
    fn reads_arguments() {
        for (yaml, message) in [
            ("path: etc/x\nline: a\n", "must be absolute"),
            ("path: /etc/x\n", "needs `line`"),
            (
                "path: /etc/x\nstate: absent\n",
                "needs `line`, `regexp` or `search_string`",
            ),
            (
                "path: /etc/x\nline: a\nregexp: '('\n",
                "not a valid regular expression",
            ),
            (
                "path: /etc/x\nline: a\nbackrefs: true\n",
                "`backrefs` needs `regexp`",
            ),
            ("path: /etc/x\nline: \"a\\nb\"\n", "must be one line"),
            (
                "path: /etc/x\nline: a\nregexp: a\nsearch_string: a\n",
                "not both",
            ),
            (
                "path: /etc/x\nline: a\nbackup: true\n",
                "has no argument `backup`",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }
}
