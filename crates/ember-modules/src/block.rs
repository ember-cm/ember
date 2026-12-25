use ember_model::{Error, Node, Value};
use ember_protocol::{Change, Text};
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::copy::ownership;
use crate::file::Overlay;
use crate::textfile::{Target, joined, rewrite};
use crate::{Outcome, Stop};

pub const NAME: &str = "blockinfile";
const DEFAULT_MARKER: &str = "# {mark} EMBER MANAGED BLOCK";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    End,
    Start,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub path: String,
    pub block: String,
    pub begin: String,
    pub end: String,
    pub present: bool,
    pub create: bool,
    pub place: Place,
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
}

fn flag(node: &Node, key: &str) -> Result<bool, Error> {
    match node.value {
        Value::Bool(flag) => Ok(flag),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be true or false"),
        )),
    }
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    if let Value::Map(entries) = &node.value {
        for (key, hint) in [
            ("backup", "keep earlier versions in version control instead"),
            ("validate", "`validate` is not supported yet for blocks"),
            (
                "append_newline",
                "a block is always written on its own lines",
            ),
            (
                "prepend_newline",
                "a block is always written on its own lines",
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
            "block",
            "marker",
            "marker_begin",
            "marker_end",
            "state",
            "create",
            "insertafter",
            "insertbefore",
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
    let block = match entries.get("block") {
        Some(block) => text(block, "block")?,
        None if !present => String::new(),
        None => {
            return Err(Error::new(
                node.origin.clone(),
                format!("`{NAME}` needs `block`"),
            ));
        }
    };
    let single = |key: &str, default: &str| -> Result<String, Error> {
        match entries.get(key) {
            None => Ok(default.to_owned()),
            Some(value) => {
                let found = text(value, key)?;
                if found.is_empty() || found.contains('\n') {
                    return Err(Error::new(
                        value.origin.clone(),
                        format!("`{key}` must be one non-empty line"),
                    ));
                }
                Ok(found)
            }
        }
    };
    let marker = single("marker", DEFAULT_MARKER)?;
    if !marker.contains("{mark}")
        && let Some(value) = entries.get("marker")
    {
        return Err(Error::new(
            value.origin.clone(),
            "`marker` must contain {mark}, which becomes BEGIN and END",
        ));
    }
    let begin = marker.replace("{mark}", &single("marker_begin", "BEGIN")?);
    let end = marker.replace("{mark}", &single("marker_end", "END")?);
    if begin == end {
        return Err(Error::new(
            node.origin.clone(),
            "the begin and end markers must differ",
        ));
    }
    let place = match (entries.get("insertafter"), entries.get("insertbefore")) {
        (Some(_), Some(other)) => {
            return Err(Error::new(
                other.origin.clone(),
                "give `insertafter` or `insertbefore`, not both",
            ));
        }
        (Some(after), None) => match text(after, "insertafter")?.as_str() {
            "EOF" => Place::End,
            _ => {
                return Err(Error::new(
                    after.origin.clone(),
                    "`insertafter` only supports EOF yet",
                ));
            }
        },
        (None, Some(before)) => match text(before, "insertbefore")?.as_str() {
            "BOF" => Place::Start,
            _ => {
                return Err(Error::new(
                    before.origin.clone(),
                    "`insertbefore` only supports BOF yet",
                ));
            }
        },
        (None, None) => Place::End,
    };
    let owned = ownership(entries, &path, path_node, node)?;
    Ok(Args {
        path,
        block,
        begin,
        end,
        present,
        create: entries
            .get("create")
            .map(|node| flag(node, "create"))
            .transpose()?
            .unwrap_or(false),
        place,
        mode: owned.mode,
        owner: owned.owner,
        group: owned.group,
    })
}

pub(crate) fn edit(content: &str, args: &Args) -> Result<String, String> {
    let lines: Vec<&str> = content.lines().collect();
    let begin = lines.iter().position(|line| *line == args.begin);
    let end = begin.and_then(|start| {
        lines
            .iter()
            .skip(start + 1)
            .position(|line| *line == args.end)
            .map(|offset| start + 1 + offset)
    });
    let mut block = Vec::new();
    if args.present {
        block.push(args.begin.as_str());
        block.extend(args.block.lines());
        block.push(args.end.as_str());
    }
    let result: Vec<&str> = match (begin, end) {
        (Some(start), Some(stop)) => lines
            .get(..start)
            .unwrap_or_default()
            .iter()
            .copied()
            .chain(block)
            .chain(lines.get(stop + 1..).unwrap_or_default().iter().copied())
            .collect(),
        (Some(_), None) => {
            return Err(format!(
                "the file has the line `{}` but not `{}`; fix it by hand first",
                args.begin, args.end
            ));
        }
        _ if !args.present => lines,
        _ => match args.place {
            Place::End => lines.into_iter().chain(block).collect(),
            Place::Start => block.into_iter().chain(lines).collect(),
        },
    };
    Ok(joined(result))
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
        if !exists && !args.present {
            return Ok(None);
        }
        let after = edit(before, args)?;
        if exists && after == before {
            return Ok(None);
        }
        let shown = &args.path;
        let change = if !exists {
            Change::add("create", Text::new().path(shown).plain(" with the block"))
        } else if !args.present {
            Change::remove("remove", Text::new().plain("the block from ").path(shown))
        } else if before.lines().any(|line| line == args.begin) {
            Change::update("update", Text::new().plain("the block in ").path(shown))
        } else {
            Change::add("add", Text::new().plain("the block to ").path(shown))
        };
        Ok(Some((after, change)))
    })
}

#[cfg(test)]
mod tests {
    use super::{Args, Place, edit, from_node, run};

    fn args(block: &str) -> Args {
        Args {
            path: String::new(),
            block: block.to_owned(),
            begin: "# BEGIN ops".to_owned(),
            end: "# END ops".to_owned(),
            present: true,
            create: false,
            place: Place::End,
            mode: None,
            owner: None,
            group: None,
        }
    }

    #[test]
    fn blocks_are_added_replaced_and_removed() {
        let mut wanted = args("one\ntwo");
        let added = edit("first\n", &wanted).unwrap();
        assert_eq!(added, "first\n# BEGIN ops\none\ntwo\n# END ops\n");
        assert_eq!(edit(&added, &wanted).unwrap(), added);
        wanted.block = "three".to_owned();
        assert_eq!(
            edit(&format!("{added}last\n"), &wanted).unwrap(),
            "first\n# BEGIN ops\nthree\n# END ops\nlast\n"
        );
        wanted.place = Place::Start;
        assert_eq!(
            edit("first\n", &wanted).unwrap(),
            "# BEGIN ops\nthree\n# END ops\nfirst\n"
        );
        wanted.present = false;
        assert_eq!(edit(&added, &wanted).unwrap(), "first\n");
        assert!(
            edit("# BEGIN ops\nhalf\n", &wanted)
                .unwrap_err()
                .to_string()
                .contains("fix it by hand")
        );
    }

    #[test]
    fn files_change_only_when_the_block_differs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bashrc");
        let mut wanted = args("source ops");
        wanted.path = path.display().to_string();
        assert!(
            run(&wanted, None)
                .unwrap_err()
                .to_string()
                .contains("set `create: true`")
        );
        std::fs::write(&path, "# system\n").unwrap();
        let mut overlay = crate::file::Overlay::default();
        let checked = run(&wanted, Some(&mut overlay)).unwrap();
        assert_eq!(
            checked.changes,
            [format!("add the block to {}", path.display())]
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# system\n");
        assert!(run(&wanted, None).unwrap().changed);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# system\n# BEGIN ops\nsource ops\n# END ops\n"
        );
        assert!(!run(&wanted, None).unwrap().changed);
    }

    #[test]
    fn reads_arguments() {
        let parse = |yaml: &str| {
            from_node(&ember_yaml::load(yaml, "t.yml").unwrap()).map_err(|error| error.to_string())
        };
        let parsed =
            parse("path: /etc/bash.bashrc\nmarker: '# {mark} ops shell'\nblock: hi\n").unwrap();
        assert_eq!(
            (parsed.begin.as_str(), parsed.end.as_str()),
            ("# BEGIN ops shell", "# END ops shell")
        );
        for (yaml, message) in [
            ("path: etc/x\nblock: a\n", "must be absolute"),
            ("path: /etc/x\n", "needs `block`"),
            (
                "path: /etc/x\nblock: a\nmarker: '# ops'\n",
                "must contain {mark}",
            ),
            (
                "path: /etc/x\nblock: a\ninsertafter: '^foo'\n",
                "only supports EOF",
            ),
            (
                "path: /etc/x\nblock: a\nbackup: true\n",
                "has no argument `backup`",
            ),
        ] {
            let error = parse(yaml).unwrap_err().to_string();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }
}
