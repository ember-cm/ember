use std::collections::{BTreeMap, BTreeSet};

use crate::client::identifier;

pub const GRANT: &str = "GRANT";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Target {
    db: String,
    table: String,
}

impl Target {
    fn parse(text: &str) -> Result<Self, String> {
        let (db, rest) = name(text.trim())?;
        let rest = rest
            .strip_prefix('.')
            .ok_or_else(|| format!("`{text}` must be `database.table`"))?;
        let (table, rest) = name(rest)?;
        if !rest.is_empty() {
            return Err(format!("`{text}` must be `database.table`"));
        }
        Ok(Self { db, table })
    }

    pub fn sql(&self) -> String {
        let part = |name: &str| {
            if name == "*" {
                "*".to_owned()
            } else {
                identifier(name)
            }
        };
        format!("{}.{}", part(&self.db), part(&self.table))
    }

    pub fn shown(&self) -> String {
        format!("{}.{}", self.db, self.table)
    }
}

fn name(text: &str) -> Result<(String, &str), String> {
    if let Some(rest) = text.strip_prefix('`') {
        let mut name = String::new();
        let mut characters = rest.char_indices();
        while let Some((at, character)) = characters.next() {
            if character != '`' {
                name.push(character);
            } else if rest.get(at + 1..at + 2) == Some("`") {
                name.push('`');
                characters.next();
            } else {
                return Ok((name, rest.get(at + 1..).unwrap_or_default()));
            }
        }
        return Err(format!("`{text}` has an unclosed backtick"));
    }
    let end = text.find('.').unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    if name.is_empty() {
        return Err(format!("`{text}` names no database or table"));
    }
    Ok((name.to_owned(), rest))
}

pub type Privileges = BTreeMap<Target, BTreeSet<String>>;

fn privilege(text: &str) -> Result<String, String> {
    let words: Vec<String> = text.split_whitespace().map(str::to_uppercase).collect();
    let joined = words.join(" ");
    if joined.is_empty()
        || !joined
            .chars()
            .all(|character| character.is_ascii_uppercase() || character == '_' || character == ' ')
    {
        return Err(format!("`{}` is not a privilege", text.trim()));
    }
    Ok(match joined.as_str() {
        "ALL PRIVILEGES" => "ALL".to_owned(),
        "GRANT OPTION" => GRANT.to_owned(),
        _ => joined,
    })
}

pub fn wanted(text: &str) -> Result<Privileges, String> {
    let mut privileges = Privileges::new();
    for entry in text.split('/').filter(|entry| !entry.trim().is_empty()) {
        let (target, list) = entry
            .rsplit_once(':')
            .ok_or_else(|| format!("`{entry}` must be `database.table:PRIVILEGE,...`"))?;
        let set = privileges.entry(Target::parse(target)?).or_default();
        for item in list.split(',') {
            set.insert(privilege(item)?);
        }
    }
    Ok(privileges)
}

fn outside_parentheses(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (at, character) in text.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(text.get(start..at).unwrap_or_default());
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(text.get(start..).unwrap_or_default());
    parts
}

pub fn current(lines: &[String]) -> Privileges {
    let mut privileges = Privileges::new();
    for line in lines {
        let Some(rest) = line.strip_prefix("GRANT ") else {
            continue;
        };
        let Some((list, rest)) = rest.split_once(" ON ") else {
            continue;
        };
        let Some((target, rest)) = rest.split_once(" TO ") else {
            continue;
        };
        let Ok(target) = Target::parse(target) else {
            continue;
        };
        let set = privileges.entry(target).or_default();
        for item in outside_parentheses(list) {
            let item = item.trim();
            match privilege(item) {
                Ok(name) if name == "USAGE" => {}
                Ok(name) => {
                    set.insert(name);
                }
                Err(_) => {
                    set.insert(item.to_owned());
                }
            }
        }
        if rest.ends_with(" WITH GRANT OPTION") {
            set.insert(GRANT.to_owned());
        }
    }
    privileges.retain(|_, set| !set.is_empty());
    privileges
}

#[cfg(test)]
mod tests {
    use super::{current, wanted};

    fn shown(privileges: &super::Privileges) -> Vec<String> {
        privileges
            .iter()
            .map(|(target, set)| {
                format!(
                    "{}:{}",
                    target.shown(),
                    set.iter().cloned().collect::<Vec<_>>().join(",")
                )
            })
            .collect()
    }

    #[test]
    fn wanted_privileges_are_read_and_normalised() {
        let parsed =
            wanted("*.*:process, replication client/`my.db`.*:ALL PRIVILEGES,grant").unwrap();
        assert_eq!(
            shown(&parsed),
            vec!["*.*:PROCESS,REPLICATION CLIENT", "my.db.*:ALL,GRANT"]
        );
        assert_eq!(
            wanted("app.*:SELECT; DROP").unwrap_err(),
            "`SELECT; DROP` is not a privilege"
        );
        assert_eq!(
            wanted("app:SELECT").unwrap_err(),
            "`app` must be `database.table`"
        );
    }

    #[test]
    fn show_grants_lines_are_read() {
        let lines = [
            "GRANT USAGE ON *.* TO `app`@`localhost`",
            "GRANT PROCESS, REPLICATION CLIENT ON *.* TO `exporter`@`localhost`",
            "GRANT BACKUP_ADMIN,AUDIT_ADMIN ON *.* TO `exporter`@`localhost`",
            "GRANT ALL PRIVILEGES ON `app`.* TO `app`@`localhost` WITH GRANT OPTION",
            "GRANT SELECT (`a`, `b`) ON `app`.`t` TO `app`@`localhost`",
            "GRANT `role` TO `app`@`localhost`",
        ]
        .map(str::to_owned);
        assert_eq!(
            shown(&current(&lines)),
            vec![
                "*.*:AUDIT_ADMIN,BACKUP_ADMIN,PROCESS,REPLICATION CLIENT",
                "app.*:ALL,GRANT",
                "app.t:SELECT (`a`, `b`)",
            ]
        );
    }
}
