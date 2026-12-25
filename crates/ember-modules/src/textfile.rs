use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use ember_model::{Error, Node};
use ember_protocol::{Change, Data, Text};
use regex_lite::Regex;

use crate::args::text;
use crate::copy::replace;
use crate::file::{Meta, Overlay, Wanted, attributes, parent_exists};
use crate::{Outcome, Stop, map};

pub(crate) struct Target<'a> {
    pub path: &'a str,
    pub create: bool,
    pub mode: Option<u32>,
    pub owner: Option<&'a str>,
    pub group: Option<&'a str>,
}

pub(crate) type Edited = Option<(String, Change)>;

pub(crate) fn rewrite(
    target: &Target<'_>,
    overlay: Option<&mut Overlay>,
    edit: impl FnOnce(&str, bool) -> Result<Edited, Stop>,
) -> Result<Outcome, Stop> {
    let path = PathBuf::from(target.path);
    let shown = path.display().to_string();
    if overlay.as_deref().is_some_and(|view| view.recorded(&path)) {
        return Ok(Outcome::unknown(
            Text::new()
                .path(&shown)
                .plain(" would be written by an earlier task"),
        ));
    }
    let before = match fs::read_to_string(&path) {
        Ok(content) => Some(content),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return Err(format!(
                "cannot read `{shown}`: {error} (run the task with `become: true`)"
            )
            .into());
        }
        Err(error) => return Err(format!("cannot read `{shown}`: {error}").into()),
    };
    let edited = edit(before.as_deref().unwrap_or_default(), before.is_some())?;
    if before.is_none() {
        if edited.is_none() {
            return Ok(outcome(Vec::new(), target.path));
        }
        if !target.create {
            return Err(
                format!("`{shown}` does not exist; set `create: true` to create it").into(),
            );
        }
        parent_exists(&path, overlay.as_deref())?;
    }
    let wanted = Wanted::from_parts(target.owner, target.group, target.mode)?;
    let current = fs::metadata(&path).ok().map(|meta| Meta::of(&meta));
    let mut actions = Vec::new();
    attributes(
        &wanted,
        &path,
        Some(current.unwrap_or_else(Meta::created)),
        false,
        &mut actions,
    );
    let mut changes = Vec::new();
    let after = edited.map(|(after, change)| {
        changes.push(change);
        after
    });
    changes.extend(actions.iter().map(crate::file::Action::describe));
    match (overlay, after) {
        (Some(view), after) => {
            if after.is_some() && before.is_none() {
                view.record(
                    &path,
                    crate::file::Found::File(wanted.over(Meta::created())),
                    true,
                );
            }
        }
        (None, Some(after)) => {
            let fallback = Meta {
                mode: Some(0o644),
                ..Meta::created()
            };
            replace(
                &path,
                after.as_bytes(),
                wanted.over(current.unwrap_or(fallback)),
                None,
            )?;
        }
        (None, None) => {
            for action in &actions {
                action.apply()?;
            }
        }
    }
    Ok(outcome(changes, target.path))
}

pub(crate) fn joined<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut text = lines.into_iter().collect::<Vec<_>>().join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

fn outcome(changes: Vec<Change>, path: &str) -> Outcome {
    Outcome {
        changed: !changes.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data: map(vec![("path", Data::Str(path.to_owned()))]),
    }
}

pub(crate) fn pattern(node: &Node, key: &str) -> Result<String, Error> {
    let found = text(node, key)?;
    Regex::new(&found).map_err(|error| {
        Error::new(
            node.origin.clone(),
            format!("`{key}` is not a valid regular expression: {error}"),
        )
    })?;
    Ok(found)
}

pub(crate) fn compile(pattern: &str) -> Result<Regex, String> {
    Regex::new(pattern)
        .map_err(|error| format!("`{pattern}` is not a valid regular expression: {error}"))
}

pub(crate) fn template(line: &str) -> String {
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
