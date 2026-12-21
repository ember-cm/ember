use ember_model::{Origin, Tag};

use crate::Error;

const KNOWN: &str = "Ember's tags are !append, !prepend, !unique, !replace, !delete, !merge_by:<key> and !encrypted";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Scalar,
    List,
    Map,
}

impl Kind {
    fn describe(self) -> &'static str {
        match self {
            Self::Scalar => "a single value",
            Self::List => "a list",
            Self::Map => "a map",
        }
    }
}

pub(crate) fn parse(
    tag: Option<&saphyr_parser::Tag>,
    kind: Kind,
    origin: &Origin,
) -> Result<Option<Tag>, Error> {
    let Some(tag) = tag else {
        return Ok(None);
    };
    let shown = format!("{}{}", tag.handle, tag.suffix);
    if tag.handle != "!" {
        return Err(Error::new(origin.clone(), format!("unsupported tag `{shown}`")).hint(KNOWN));
    }
    let parsed = match tag.suffix.as_str() {
        "append" => Tag::Append,
        "prepend" => Tag::Prepend,
        "unique" => Tag::Unique,
        "replace" => Tag::Replace,
        "delete" => Tag::Delete,
        "encrypted" => Tag::Encrypted,
        "vault" => {
            return Err(
                Error::new(origin.clone(), "Ansible Vault values are not supported")
                    .hint("encrypt single values with !encrypted"),
            );
        }
        "unsafe" => {
            return Err(Error::new(origin.clone(), "`!unsafe` is not supported yet"));
        }
        other => match other.strip_prefix("merge_by:") {
            Some(key) if is_key_name(key) => Tag::MergeBy(key.to_owned()),
            Some(_) => {
                return Err(Error::new(origin.clone(), format!("invalid tag `{shown}`"))
                    .hint("name the key to merge by, such as !merge_by:name"));
            }
            None if other == "merge_by" => {
                return Err(Error::new(origin.clone(), "`!merge_by` needs a key")
                    .hint("name the key to merge by, such as !merge_by:name"));
            }
            None => {
                return Err(
                    Error::new(origin.clone(), format!("unknown tag `{shown}`")).hint(KNOWN)
                );
            }
        },
    };
    let fits = match parsed {
        Tag::Append | Tag::Prepend | Tag::Unique | Tag::MergeBy(_) => kind == Kind::List,
        Tag::Encrypted => kind == Kind::Scalar,
        Tag::Replace | Tag::Delete => true,
    };
    if !fits {
        let applies = if parsed == Tag::Encrypted {
            "it applies to single text values only"
        } else {
            "it applies to lists only"
        };
        return Err(Error::new(
            origin.clone(),
            format!("`{parsed}` cannot be used on {}", kind.describe()),
        )
        .hint(applies));
    }
    Ok(Some(parsed))
}

fn is_key_name(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
