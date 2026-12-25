use ember_model::{Error, Node, Value};
use ember_protocol::{Change, Text};
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::copy::ownership;
use crate::file::Overlay;
use crate::textfile::{Target, compile, pattern, rewrite, template};
use crate::{Outcome, Stop};

pub const NAME: &str = "replace";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub path: String,
    pub regexp: String,
    pub replace: String,
    pub after: Option<String>,
    pub before: Option<String>,
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    if let Value::Map(entries) = &node.value {
        for (key, hint) in [
            ("backup", "keep earlier versions in version control instead"),
            ("validate", "`validate` is not supported yet for replace"),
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
            "path", "regexp", "replace", "after", "before", "mode", "owner", "group",
        ],
    )?;
    let needed = |key: &str| {
        entries
            .get(key)
            .ok_or_else(|| Error::new(node.origin.clone(), format!("`{NAME}` needs `{key}`")))
    };
    let path_node = needed("path")?;
    let path = text(path_node, "path")?;
    if !path.starts_with('/') {
        return Err(Error::new(
            path_node.origin.clone(),
            format!("`path` must be absolute, not `{path}`"),
        ));
    }
    let regexp = pattern(needed("regexp")?, "regexp")?;
    let optional = |key: &str| entries.get(key).map(|node| pattern(node, key)).transpose();
    let owned = ownership(entries, &path, path_node, node)?;
    Ok(Args {
        path,
        regexp,
        replace: entries
            .get("replace")
            .map(|node| text(node, "replace"))
            .transpose()?
            .unwrap_or_default(),
        after: optional("after")?,
        before: optional("before")?,
        mode: owned.mode,
        owner: owned.owner,
        group: owned.group,
    })
}

fn section(content: &str, args: &Args) -> Result<Option<(usize, usize)>, String> {
    let start = match &args.after {
        None => 0,
        Some(after) => match compile(&format!("(?m){after}"))?.find(content) {
            Some(found) => found.end(),
            None => return Ok(None),
        },
    };
    let rest = content.get(start..).unwrap_or_default();
    let end = match &args.before {
        None => content.len(),
        Some(before) => {
            let regex = compile(&format!("(?m){before}"))?;
            let found = if args.after.is_some() {
                regex.find(rest)
            } else {
                regex.find_iter(rest).last()
            };
            match found {
                Some(found) => start + found.start(),
                None => return Ok(None),
            }
        }
    };
    Ok(Some((start, end)))
}

pub(crate) fn edit(content: &str, args: &Args) -> Result<Option<(String, usize)>, String> {
    let Some((start, end)) = section(content, args)? else {
        return Ok(None);
    };
    let regex = compile(&format!("(?m){}", args.regexp))?;
    let part = content.get(start..end).unwrap_or_default();
    let count = regex.find_iter(part).count();
    if count == 0 {
        return Ok(None);
    }
    let replaced = regex.replace_all(part, template(&args.replace).as_str());
    if replaced == part {
        return Ok(None);
    }
    let after = [
        content.get(..start).unwrap_or_default(),
        &replaced,
        content.get(end..).unwrap_or_default(),
    ]
    .concat();
    Ok(Some((after, count)))
}

pub(crate) fn run(args: &Args, overlay: Option<&mut Overlay>) -> Result<Outcome, Stop> {
    let target = Target {
        path: &args.path,
        create: false,
        mode: args.mode,
        owner: args.owner.as_deref(),
        group: args.group.as_deref(),
    };
    rewrite(&target, overlay, |before, exists| {
        if !exists {
            return Err(format!("`{}` does not exist", args.path).into());
        }
        let Some((after, count)) = edit(before, args)? else {
            return Ok(None);
        };
        let what = if count == 1 {
            "1 match in ".to_owned()
        } else {
            format!("{count} matches in ")
        };
        let change = Change::update("replace", Text::new().plain(what).path(&args.path));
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
    fn matches_are_replaced_in_the_whole_file_or_a_section() {
        let hosts = "127.0.0.1 old\n10.0.0.1 old.lan old\n";
        assert_eq!(
            edited(hosts, "regexp: '\\bold\\b'\nreplace: new\n").unwrap(),
            "127.0.0.1 new\n10.0.0.1 new.lan new\n"
        );
        assert_eq!(
            edited(hosts, "regexp: '^(\\S+) old$'\nreplace: '\\1 new'\n").unwrap(),
            "127.0.0.1 new\n10.0.0.1 old.lan old\n"
        );
        assert_eq!(edited(hosts, "regexp: missing\n"), None);
        assert_eq!(edited(hosts, "regexp: new\nreplace: new\n"), None);
        let ini = "[a]\nx=1\n[b]\nx=1\n[c]\nx=1\n";
        assert_eq!(
            edited(ini, "regexp: '^x=1'\nreplace: x=2\nafter: '\\[b\\]'\n").unwrap(),
            "[a]\nx=1\n[b]\nx=2\n[c]\nx=2\n"
        );
        assert_eq!(
            edited(
                ini,
                "regexp: '^x=1'\nreplace: x=2\nafter: '\\[b\\]'\nbefore: '\\[c\\]'\n"
            )
            .unwrap(),
            "[a]\nx=1\n[b]\nx=2\n[c]\nx=1\n"
        );
        assert_eq!(
            edited(ini, "regexp: '^x=1'\nreplace: x=2\nbefore: '\\[c\\]'\n").unwrap(),
            "[a]\nx=2\n[b]\nx=2\n[c]\nx=1\n"
        );
        assert_eq!(edited(ini, "regexp: x\nafter: '\\[z\\]'\n"), None);
        assert_eq!(edited("a=1\n", "regexp: '^a=.*\\n'\n").unwrap(), "");
    }

    #[test]
    fn files_change_only_when_a_match_differs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conf");
        let args = parse(&format!(
            "path: {}\nregexp: '^#?(Port) .*'\nreplace: '\\1 2222'\n",
            path.display()
        ))
        .unwrap();
        assert!(
            run(&args, None)
                .unwrap_err()
                .to_string()
                .contains("does not exist")
        );
        std::fs::write(&path, "#Port 22\n").unwrap();
        let mut overlay = crate::file::Overlay::default();
        let checked = run(&args, Some(&mut overlay)).unwrap();
        assert_eq!(
            checked.changes,
            [format!("replace 1 match in {}", path.display())]
        );
        assert!(run(&args, None).unwrap().changed);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Port 2222\n");
        assert!(!run(&args, None).unwrap().changed);
    }

    #[test]
    fn reads_arguments() {
        for (yaml, message) in [
            ("path: etc/x\nregexp: a\n", "must be absolute"),
            ("path: /etc/x\n", "needs `regexp`"),
            (
                "path: /etc/x\nregexp: '('\n",
                "not a valid regular expression",
            ),
            (
                "path: /etc/x\nregexp: a\nafter: '['\n",
                "not a valid regular expression",
            ),
            (
                "path: /etc/x\nregexp: a\nbackup: true\n",
                "has no argument `backup`",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }
}
