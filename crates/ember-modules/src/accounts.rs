use ember_protocol::{Change, Text};
use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::args::{fields, secret, text, texts};
use crate::copy::replace;
use crate::file::Meta;
use crate::{Outcome, map};

pub const USER: &str = "user";
pub const GROUP: &str = "group";
pub const AUTHORIZED_KEY: &str = "authorized_key";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupArgs {
    pub name: String,
    pub present: bool,
    pub system: bool,
    pub gid: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserArgs {
    pub name: String,
    pub present: bool,
    pub system: bool,
    pub uid: Option<u32>,
    pub group: Option<String>,
    pub groups: Option<Vec<String>>,
    pub append: bool,
    pub shell: Option<String>,
    pub home: Option<String>,
    pub create_home: bool,
    pub comment: Option<String>,
    pub password: Option<String>,
    pub remove: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyArgs {
    pub user: String,
    pub keys: Vec<String>,
    pub options: Option<String>,
    pub present: bool,
    pub exclusive: bool,
    pub manage_dir: bool,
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

fn id(node: &Node, key: &str) -> Result<u32, Error> {
    match node.value {
        Value::Int(number) => u32::try_from(number).map_err(|_| {
            Error::new(
                node.origin.clone(),
                format!("`{key}` must be a number from 0 to 4294967295"),
            )
        }),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be a number"),
        )),
    }
}

fn state(node: Option<&Node>) -> Result<bool, Error> {
    let Some(node) = node else {
        return Ok(true);
    };
    match text(node, "state")?.as_str() {
        "present" => Ok(true),
        "absent" => Ok(false),
        other => Err(
            Error::new(node.origin.clone(), format!("`state` cannot be `{other}`"))
                .hint("it is one of present, absent"),
        ),
    }
}

pub(crate) fn account_name(node: &Node, key: &str) -> Result<String, Error> {
    let name = text(node, key)?;
    let valid = !name.is_empty()
        && name.len() <= 32
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if valid {
        Ok(name)
    } else {
        Err(Error::new(
            node.origin.clone(),
            format!("`{name}` is not a valid account name"),
        ))
    }
}

fn line_text(node: &Node, key: &str) -> Result<String, Error> {
    let value = text(node, key)?;
    if value.contains([':', '\n']) {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{key}` cannot contain `:` or a line break"),
        ));
    }
    Ok(value)
}

fn absolute(node: &Node, key: &str) -> Result<String, Error> {
    let path = line_text(node, key)?;
    if path.starts_with('/') {
        Ok(path)
    } else {
        Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be absolute, not `{path}`"),
        ))
    }
}

pub fn group_args(node: &Node) -> Result<GroupArgs, Error> {
    let entries = fields(GROUP, node, &["name", "state", "system", "gid"])?;
    let name = entries
        .get("name")
        .ok_or_else(|| Error::new(node.origin.clone(), "`group` needs `name`"))?;
    Ok(GroupArgs {
        name: account_name(name, "name")?,
        present: state(entries.get("state"))?,
        system: entries
            .get("system")
            .map(|node| flag(node, "system"))
            .transpose()?
            .unwrap_or(false),
        gid: entries.get("gid").map(|node| id(node, "gid")).transpose()?,
    })
}

pub fn user_args(node: &Node) -> Result<UserArgs, Error> {
    if let Value::Map(entries) = &node.value {
        for (key, hint) in [
            ("update_password", "the password is set whenever it differs"),
            (
                "generate_ssh_key",
                "generating ssh keys is not supported yet",
            ),
            ("move_home", "moving home directories is not supported yet"),
        ] {
            if let Some(value) = entries.get(key) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`user` has no argument `{key}`"),
                )
                .hint(hint));
            }
        }
    }
    let entries = fields(
        USER,
        node,
        &[
            "name",
            "state",
            "system",
            "uid",
            "group",
            "groups",
            "append",
            "shell",
            "home",
            "create_home",
            "comment",
            "password",
            "remove",
        ],
    )?;
    let name = entries
        .get("name")
        .ok_or_else(|| Error::new(node.origin.clone(), "`user` needs `name`"))?;
    let optional_flag = |key: &str, default: bool| {
        entries
            .get(key)
            .map(|node| flag(node, key))
            .transpose()
            .map(|found| found.unwrap_or(default))
    };
    let groups = match entries.get("groups") {
        None => None,
        Some(node) => {
            let names = match &node.value {
                Value::List(_) => texts(node, "groups")?,
                _ => text(node, "groups")?
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned)
                    .collect(),
            };
            for group in &names {
                let probe = Node {
                    value: Value::Str(group.clone()),
                    tag: None,
                    origin: node.origin.clone(),
                };
                account_name(&probe, "groups")?;
            }
            Some(names)
        }
    };
    let password = match entries.get("password") {
        None => None,
        Some(node) => {
            let hash = line_text(node, "password")?;
            if !hash.starts_with('$') && hash != "!" && hash != "*" {
                return Err(Error::new(
                    node.origin.clone(),
                    "`password` must be a crypt hash, not the plain password",
                )
                .hint("hash it, such as `{{ password | password_hash('sha512') }}`"));
            }
            if !secret(node) && hash.starts_with('$') {
                return Err(Error::new(
                    node.origin.clone(),
                    "`password` must come from a secret value",
                )
                .hint("mark the value as secret so the hash stays out of logs"));
            }
            Some(hash)
        }
    };
    Ok(UserArgs {
        name: account_name(name, "name")?,
        present: state(entries.get("state"))?,
        system: optional_flag("system", false)?,
        uid: entries.get("uid").map(|node| id(node, "uid")).transpose()?,
        group: entries
            .get("group")
            .map(|node| account_name(node, "group"))
            .transpose()?,
        groups,
        append: optional_flag("append", false)?,
        shell: entries
            .get("shell")
            .map(|node| absolute(node, "shell"))
            .transpose()?,
        home: entries
            .get("home")
            .map(|node| absolute(node, "home"))
            .transpose()?,
        create_home: optional_flag("create_home", true)?,
        comment: entries
            .get("comment")
            .map(|node| line_text(node, "comment"))
            .transpose()?,
        password,
        remove: optional_flag("remove", false)?,
    })
}

pub fn key_args(node: &Node) -> Result<KeyArgs, Error> {
    let entries = fields(
        AUTHORIZED_KEY,
        node,
        &[
            "user",
            "key",
            "key_options",
            "state",
            "exclusive",
            "manage_dir",
        ],
    )?;
    let user = entries
        .get("user")
        .ok_or_else(|| Error::new(node.origin.clone(), "`authorized_key` needs `user`"))?;
    let key_node = entries
        .get("key")
        .ok_or_else(|| Error::new(node.origin.clone(), "`authorized_key` needs `key`"))?;
    let key_text = text(key_node, "key")?;
    if key_text.starts_with("http://") || key_text.starts_with("https://") {
        return Err(Error::new(
            key_node.origin.clone(),
            "`key` must hold the keys themselves, not a URL",
        )
        .hint("fetch them with a `uri` task first"));
    }
    let keys: Vec<String> = key_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    if keys.is_empty() {
        return Err(Error::new(key_node.origin.clone(), "`key` holds no key"));
    }
    for line in &keys {
        if parse_key(line).is_none() {
            return Err(Error::new(
                key_node.origin.clone(),
                "`key` holds a line that is not a public key",
            ));
        }
    }
    let options = match entries.get("key_options") {
        None => None,
        Some(node) => {
            let value = text(node, "key_options")?;
            if value.contains('\n') {
                return Err(Error::new(
                    node.origin.clone(),
                    "`key_options` cannot contain a line break",
                ));
            }
            Some(value).filter(|value| !value.is_empty())
        }
    };
    let optional_flag = |key: &str, default: bool| {
        entries
            .get(key)
            .map(|node| flag(node, key))
            .transpose()
            .map(|found| found.unwrap_or(default))
    };
    Ok(KeyArgs {
        user: account_name(user, "user")?,
        keys,
        options,
        present: state(entries.get("state"))?,
        exclusive: optional_flag("exclusive", false)?,
        manage_dir: optional_flag("manage_dir", true)?,
    })
}

#[derive(Clone, Debug)]
pub(crate) struct Host {
    pub etc: PathBuf,
    pub prefix: Vec<String>,
}

impl Host {
    pub(crate) fn real() -> Self {
        Self {
            etc: PathBuf::from("/etc"),
            prefix: Vec::new(),
        }
    }

    fn table(&self, name: &str) -> Result<Vec<Vec<String>>, String> {
        let path = self.etc.join(name);
        let content = fs::read_to_string(&path)
            .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
        Ok(content
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| line.split(':').map(str::to_owned).collect())
            .collect())
    }

    fn call(&self, program: &str, args: &[String], input: Option<&str>) -> Result<(), String> {
        let mut argv: Vec<String> = self.prefix.clone();
        argv.push(program.to_owned());
        argv.extend(args.iter().cloned());
        let (first, rest) = argv.split_first().ok_or("nothing to run")?;
        let mut child = Command::new(first)
            .args(rest)
            .env("LC_ALL", "C")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("cannot run `{program}`: {error}"))?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin
                .write_all(input.as_bytes())
                .map_err(|error| format!("cannot write to `{program}`: {error}"))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|error| format!("cannot run `{program}`: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            if message.contains("Permission denied") || message.contains("cannot lock") {
                Err(format!(
                    "`{program}` failed: {message} (run the task with `become: true`)"
                ))
            } else {
                Err(format!("`{program}` failed: {message}"))
            }
        }
    }
}

struct Passwd {
    uid: u32,
    gid: u32,
    comment: String,
    home: String,
    shell: String,
}

fn number(text: &str) -> u32 {
    text.parse().unwrap_or(u32::MAX)
}

fn passwd(host: &Host, name: &str) -> Result<Option<Passwd>, String> {
    Ok(host
        .table("passwd")?
        .into_iter()
        .find(|row| row.first().map(String::as_str) == Some(name))
        .map(|row| {
            let field = |index: usize| row.get(index).cloned().unwrap_or_default();
            Passwd {
                uid: number(&field(2)),
                gid: number(&field(3)),
                comment: field(4),
                home: field(5),
                shell: field(6),
            }
        }))
}

struct Groups(Vec<Vec<String>>);

impl Groups {
    fn read(host: &Host) -> Result<Self, String> {
        host.table("group").map(Self)
    }

    fn gid(&self, name: &str) -> Option<u32> {
        self.0
            .iter()
            .find(|row| row.first().map(String::as_str) == Some(name))
            .and_then(|row| row.get(2))
            .map(|gid| number(gid))
    }

    fn name(&self, gid: u32) -> Option<&str> {
        self.0
            .iter()
            .find(|row| row.get(2).map(|value| number(value)) == Some(gid))
            .and_then(|row| row.first())
            .map(String::as_str)
    }

    fn of(&self, user: &str) -> BTreeSet<String> {
        self.0
            .iter()
            .filter(|row| {
                row.get(3)
                    .is_some_and(|members| members.split(',').any(|member| member == user))
            })
            .filter_map(|row| row.first().cloned())
            .collect()
    }
}

fn outcome(changes: Vec<Change>, data: Data) -> Outcome {
    Outcome {
        changed: !changes.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data,
    }
}

pub fn group(args: &GroupArgs, check: bool) -> Result<Outcome, String> {
    group_on(&Host::real(), args, check)
}

pub(crate) fn group_on(host: &Host, args: &GroupArgs, check: bool) -> Result<Outcome, String> {
    let groups = Groups::read(host)?;
    let current = groups.gid(&args.name);
    let mut changes = Vec::new();
    let mut command = Vec::new();
    let mut program = "";
    match (args.present, current) {
        (true, None) => {
            program = "groupadd";
            if args.system {
                command.push("--system".to_owned());
            }
            if let Some(gid) = args.gid {
                command.extend(["--gid".to_owned(), gid.to_string()]);
            }
            changes.push(Change::add(
                "create",
                Text::new().plain("the group ").name(&args.name),
            ));
        }
        (true, Some(gid)) => {
            if let Some(wanted) = args.gid.filter(|wanted| *wanted != gid) {
                program = "groupmod";
                command.extend(["--gid".to_owned(), wanted.to_string()]);
                changes.push(Change::update(
                    "change",
                    Text::new()
                        .plain("the gid of ")
                        .name(&args.name)
                        .detail(format!("{gid} -> {wanted}")),
                ));
            }
        }
        (false, Some(_)) => {
            program = "groupdel";
            changes.push(Change::remove(
                "remove",
                Text::new().plain("the group ").name(&args.name),
            ));
        }
        (false, None) => {}
    }
    if !program.is_empty() && !check {
        command.push(args.name.clone());
        host.call(program, &command, None)?;
    }
    let gid = if check || !args.present {
        args.gid.or(current)
    } else {
        Groups::read(host)?.gid(&args.name)
    };
    Ok(outcome(
        changes,
        map(vec![
            ("name", Data::Str(args.name.clone())),
            (
                "gid",
                gid.map_or(Data::Null, |gid| Data::Int(i64::from(gid))),
            ),
            ("state", Data::Str(state_name(args.present))),
        ]),
    ))
}

fn state_name(present: bool) -> String {
    if present { "present" } else { "absent" }.to_owned()
}

fn shadow(host: &Host, name: &str) -> Result<Option<String>, String> {
    let path = host.etc.join("shadow");
    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return Err(format!(
                "cannot read `{}` to compare the password (run the task with `become: true`)",
                path.display()
            ));
        }
        Err(error) => return Err(format!("cannot read `{}`: {error}", path.display())),
    };
    Ok(content.lines().find_map(|line| {
        let mut parts = line.split(':');
        (parts.next() == Some(name)).then(|| parts.next().unwrap_or_default().to_owned())
    }))
}

pub fn user(args: &UserArgs, check: bool) -> Result<Outcome, String> {
    user_on(&Host::real(), args, check)
}

pub(crate) fn user_on(host: &Host, args: &UserArgs, check: bool) -> Result<Outcome, String> {
    let current = passwd(host, &args.name)?;
    let groups = Groups::read(host)?;
    let mut changes = Vec::new();
    if let Some(wanted) = &args.groups {
        if !check {
            if let Some(missing) = wanted.iter().find(|group| groups.gid(group).is_none()) {
                return Err(format!("the group `{missing}` does not exist"));
            }
        }
    }
    if let Some(group) = &args.group {
        if !check && groups.gid(group).is_none() {
            return Err(format!("the group `{group}` does not exist"));
        }
    }
    let mut set_password = false;
    match (&current, args.present) {
        (None, true) => {
            let mut command = Vec::new();
            if args.system {
                command.push("--system".to_owned());
            }
            if let Some(uid) = args.uid {
                command.extend(["--uid".to_owned(), uid.to_string()]);
            }
            if let Some(group) = &args.group {
                command.extend(["--gid".to_owned(), group.clone()]);
            }
            if let Some(list) = args.groups.as_ref().filter(|list| !list.is_empty()) {
                command.extend(["--groups".to_owned(), list.join(",")]);
            }
            if let Some(shell) = &args.shell {
                command.extend(["--shell".to_owned(), shell.clone()]);
            }
            if let Some(home) = &args.home {
                command.extend(["--home-dir".to_owned(), home.clone()]);
            }
            if let Some(comment) = &args.comment {
                command.extend(["--comment".to_owned(), comment.clone()]);
            }
            command.push(if args.create_home {
                "--create-home".to_owned()
            } else {
                "--no-create-home".to_owned()
            });
            command.push(args.name.clone());
            changes.push(Change::add(
                "create",
                Text::new().plain("the user ").name(&args.name),
            ));
            if !check {
                host.call("useradd", &command, None)?;
            }
            set_password = args.password.is_some();
        }
        (Some(found), true) => {
            let mut command = Vec::new();
            if let Some(uid) = args.uid.filter(|uid| *uid != found.uid) {
                command.extend(["--uid".to_owned(), uid.to_string()]);
                changes.push(Change::update(
                    "change",
                    Text::new()
                        .plain("the uid")
                        .detail(format!("{} -> {uid}", found.uid)),
                ));
            }
            if let Some(group) = &args.group {
                if groups.gid(group) != Some(found.gid) {
                    command.extend(["--gid".to_owned(), group.clone()]);
                    let was = groups
                        .name(found.gid)
                        .map_or_else(|| found.gid.to_string(), str::to_owned);
                    changes.push(Change::update(
                        "change",
                        Text::new()
                            .plain("the primary group")
                            .detail(format!("{was} -> {group}")),
                    ));
                }
            }
            if let Some(wanted) = &args.groups {
                let primary = groups.name(found.gid).map(str::to_owned);
                let have: BTreeSet<String> = groups
                    .of(&args.name)
                    .into_iter()
                    .filter(|group| Some(group) != primary.as_ref())
                    .collect();
                let wanted: BTreeSet<String> = wanted
                    .iter()
                    .filter(|group| Some(*group) != primary.as_ref())
                    .cloned()
                    .collect();
                let missing: Vec<String> = wanted.difference(&have).cloned().collect();
                if args.append {
                    if !missing.is_empty() {
                        command.extend([
                            "--append".to_owned(),
                            "--groups".to_owned(),
                            missing.join(","),
                        ]);
                        changes.push(Change::add(
                            "add",
                            Text::new().plain("to the groups ").names(&missing),
                        ));
                    }
                } else if wanted != have {
                    let extra: Vec<String> = have.difference(&wanted).cloned().collect();
                    command.extend([
                        "--groups".to_owned(),
                        wanted.iter().cloned().collect::<Vec<_>>().join(","),
                    ]);
                    if !missing.is_empty() {
                        changes.push(Change::add(
                            "add",
                            Text::new().plain("to the groups ").names(&missing),
                        ));
                    }
                    if !extra.is_empty() {
                        changes.push(Change::remove(
                            "remove",
                            Text::new().plain("from the groups ").names(&extra),
                        ));
                    }
                }
            }
            if let Some(shell) = args.shell.as_ref().filter(|shell| **shell != found.shell) {
                command.extend(["--shell".to_owned(), shell.clone()]);
                changes.push(Change::update(
                    "change",
                    Text::new()
                        .plain("the shell")
                        .detail(format!("{} -> {shell}", found.shell)),
                ));
            }
            if let Some(home) = args.home.as_ref().filter(|home| **home != found.home) {
                command.extend(["--home".to_owned(), home.clone()]);
                changes.push(Change::update(
                    "change",
                    Text::new()
                        .plain("the home")
                        .detail(format!("{} -> {home}", found.home)),
                ));
            }
            if let Some(comment) = args
                .comment
                .as_ref()
                .filter(|comment| **comment != found.comment)
            {
                command.extend(["--comment".to_owned(), comment.clone()]);
                changes.push(Change::update(
                    "change",
                    Text::new().plain("the comment to ").name(comment),
                ));
            }
            if !command.is_empty() && !check {
                command.push(args.name.clone());
                host.call("usermod", &command, None)?;
            }
            if let Some(wanted) = &args.password {
                set_password = shadow(host, &args.name)?.as_deref() != Some(wanted.as_str());
            }
        }
        (Some(_), false) => {
            let mut command = Vec::new();
            if args.remove {
                command.push("--remove".to_owned());
            }
            command.push(args.name.clone());
            changes.push(Change::remove("remove", {
                let text = Text::new().plain("the user ").name(&args.name);
                if args.remove {
                    text.plain(" and its home")
                } else {
                    text
                }
            }));
            if !check {
                host.call("userdel", &command, None)?;
            }
        }
        (None, false) => {}
    }
    if set_password {
        changes.push(Change::update("set", "the password"));
        if !check {
            if let Some(hash) = &args.password {
                host.call(
                    "chpasswd",
                    &["--encrypted".to_owned()],
                    Some(&format!("{}:{hash}\n", args.name)),
                )?;
            }
        }
    }
    let after = if check || !args.present {
        None
    } else {
        passwd(host, &args.name)?
    };
    let shown = after.as_ref().or(current.as_ref().filter(|_| args.present));
    let text_or = |value: Option<&String>, fallback: Option<String>| {
        value.cloned().or(fallback).map_or(Data::Null, Data::Str)
    };
    Ok(outcome(
        changes,
        map(vec![
            ("name", Data::Str(args.name.clone())),
            (
                "uid",
                args.uid
                    .or(shown.map(|found| found.uid))
                    .map_or(Data::Null, |uid| Data::Int(i64::from(uid))),
            ),
            (
                "home",
                text_or(args.home.as_ref(), shown.map(|found| found.home.clone())),
            ),
            (
                "shell",
                text_or(args.shell.as_ref(), shown.map(|found| found.shell.clone())),
            ),
            ("state", Data::Str(state_name(args.present))),
        ]),
    ))
}

fn parse_key(line: &str) -> Option<(Option<String>, String, String, String)> {
    let is_type = |word: &str| {
        word.starts_with("ssh-")
            || word.starts_with("ecdsa-sha2-")
            || word.starts_with("sk-ssh-")
            || word.starts_with("sk-ecdsa-")
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    let start = words.iter().position(|word| is_type(word))?;
    let kind = (*words.get(start)?).to_owned();
    let blob = (*words.get(start + 1)?).to_owned();
    let options = (start > 0).then(|| {
        let prefix_end = line.find(&format!("{kind} {blob}")).unwrap_or(0);
        line.get(..prefix_end).unwrap_or_default().trim().to_owned()
    });
    let comment = words
        .get(start + 2..)
        .map(|rest| rest.join(" "))
        .unwrap_or_default();
    Some((
        options.filter(|options| !options.is_empty()),
        kind,
        blob,
        comment,
    ))
}

fn render(options: Option<&str>, kind: &str, blob: &str, comment: &str) -> String {
    let mut line = String::new();
    if let Some(options) = options {
        line.push_str(options);
        line.push(' ');
    }
    line.push_str(kind);
    line.push(' ');
    line.push_str(blob);
    if !comment.is_empty() {
        line.push(' ');
        line.push_str(comment);
    }
    line
}

fn shown_key(kind: &str, blob: &str, comment: &str) -> String {
    if comment.is_empty() {
        let tail = blob.get(blob.len().saturating_sub(8)..).unwrap_or(blob);
        format!("{kind} …{tail}")
    } else {
        format!("{kind} {comment}")
    }
}

pub fn authorized_key(args: &KeyArgs, check: bool) -> Result<Outcome, String> {
    authorized_key_on(&Host::real(), args, check)
}

pub(crate) fn authorized_key_on(
    host: &Host,
    args: &KeyArgs,
    check: bool,
) -> Result<Outcome, String> {
    let Some(account) = passwd(host, &args.user)? else {
        if check {
            return Ok(Outcome::unknown(
                Text::new()
                    .plain("the user ")
                    .name(&args.user)
                    .plain(" does not exist yet"),
            ));
        }
        return Err(format!("the user `{}` does not exist", args.user));
    };
    let dir = PathBuf::from(&account.home).join(".ssh");
    let path = dir.join("authorized_keys");
    let shown_path = format!("~{}/.ssh/authorized_keys", args.user);
    let before = match fs::read_to_string(&path) {
        Ok(content) => Some(content),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            None
        }
        Err(error) => {
            return Err(format!("cannot read `{}`: {error}", path.display()));
        }
    };
    let wanted: Vec<(Option<String>, String, String, String)> = args
        .keys
        .iter()
        .filter_map(|line| parse_key(line))
        .map(|(options, kind, blob, comment)| {
            (args.options.clone().or(options), kind, blob, comment)
        })
        .collect();
    let mut lines: Vec<String> = Vec::new();
    let mut placed = vec![false; wanted.len()];
    let mut changes = Vec::new();
    for line in before.as_deref().unwrap_or_default().lines() {
        let Some((_, kind, blob, comment)) = parse_key(line) else {
            lines.push(line.to_owned());
            continue;
        };
        let index = wanted.iter().position(|(_, wanted_kind, wanted_blob, _)| {
            *wanted_kind == kind && *wanted_blob == blob
        });
        match index {
            Some(index) if args.present => {
                if placed.get(index).copied().unwrap_or(true) {
                    changes.push(Change::remove(
                        "remove",
                        Text::new()
                            .plain("a duplicate of ")
                            .name(shown_key(&kind, &blob, &comment)),
                    ));
                    continue;
                }
                if let Some(flag) = placed.get_mut(index) {
                    *flag = true;
                }
                if let Some((options, kind, blob, comment)) = wanted.get(index) {
                    let desired = render(options.as_deref(), kind, blob, comment);
                    if desired != line.trim() {
                        changes.push(Change::update(
                            "update",
                            Text::new().name(shown_key(kind, blob, comment)),
                        ));
                    }
                    lines.push(desired);
                }
            }
            Some(_) => changes.push(Change::remove(
                "remove",
                Text::new().name(shown_key(&kind, &blob, &comment)),
            )),
            None if args.present && args.exclusive => {
                changes.push(Change::remove(
                    "remove",
                    Text::new().name(shown_key(&kind, &blob, &comment)),
                ));
            }
            None => lines.push(line.to_owned()),
        }
    }
    if args.present {
        for (index, (options, kind, blob, comment)) in wanted.iter().enumerate() {
            if !placed.get(index).copied().unwrap_or(true) {
                lines.push(render(options.as_deref(), kind, blob, comment));
                changes.push(Change::add(
                    "add",
                    Text::new().name(shown_key(kind, blob, comment)),
                ));
            }
        }
    }
    let mut after = lines.join("\n");
    if !after.is_empty() {
        after.push('\n');
    }
    let owner = Meta {
        uid: Some(account.uid),
        gid: Some(account.gid),
        mode: Some(0o600),
    };
    let wrong_meta = fs::metadata(&path).ok().is_some_and(|meta| {
        meta.uid() != account.uid || meta.gid() != account.gid || meta.mode() & 0o7777 != 0o600
    });
    let write =
        before.as_deref() != Some(after.as_str()) && !(before.is_none() && after.is_empty());
    if write && changes.is_empty() {
        changes.push(Change::update("rewrite", Text::new().path(&shown_path)));
    }
    if wrong_meta && !write {
        changes.push(Change::update(
            "change",
            Text::new().path(&shown_path).detail("owner and mode 0600"),
        ));
    }
    if !check && (write || wrong_meta) {
        if !dir.exists() {
            if !args.manage_dir {
                return Err(format!(
                    "`{}` does not exist and `manage_dir` is false",
                    dir.display()
                ));
            }
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|error| format!("cannot create `{}`: {error}", dir.display()))?;
            std::os::unix::fs::chown(&dir, Some(account.uid), Some(account.gid)).map_err(
                |error| format!("cannot change the owner of `{}`: {error}", dir.display()),
            )?;
        }
        replace(Path::new(&path), after.as_bytes(), owner, None)?;
    }
    Ok(outcome(
        changes,
        map(vec![
            ("user", Data::Str(args.user.clone())),
            ("path", Data::Str(path.display().to_string())),
        ]),
    ))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ember_protocol::Data;

    use super::{
        GroupArgs, Host, KeyArgs, UserArgs, authorized_key_on, group_args, group_on, key_args,
        user_args, user_on,
    };

    struct Fake {
        dir: tempfile::TempDir,
        host: Host,
    }

    impl Fake {
        fn new(passwd: &str, group: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let etc = dir.path().join("etc");
            std::fs::create_dir(&etc).unwrap();
            std::fs::write(etc.join("passwd"), passwd).unwrap();
            std::fs::write(etc.join("group"), group).unwrap();
            std::fs::write(etc.join("shadow"), "ops:$6$old:19000:0:99999:7:::\n").unwrap();
            let script = dir.path().join("fake.sh");
            std::fs::write(
                &script,
                format!(
                    "printf '%s\\n' \"$*\" >> {}/calls\ncat >> {}/stdin\n",
                    dir.path().display(),
                    dir.path().display()
                ),
            )
            .unwrap();
            let host = Host {
                etc,
                prefix: vec!["sh".to_owned(), script.display().to_string()],
            };
            Self { dir, host }
        }

        fn calls(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
        }

        fn stdin(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("stdin")).unwrap_or_default()
        }
    }

    fn user(name: &str) -> UserArgs {
        UserArgs {
            name: name.to_owned(),
            present: true,
            system: false,
            uid: None,
            group: None,
            groups: None,
            append: false,
            shell: None,
            home: None,
            create_home: true,
            comment: None,
            password: None,
            remove: false,
        }
    }

    const PASSWD: &str = "root:x:0:0:root:/root:/bin/bash\nops:x:1000:1000:Ops:/home/ops:/bin/sh\n";
    const GROUP: &str = "root:x:0:\nops:x:1000:\nsudo:x:27:ops\nadm:x:4:ops\ndocker:x:999:\n";

    #[test]
    fn groups_are_created_changed_and_removed() {
        let fake = Fake::new(PASSWD, GROUP);
        let mut args = GroupArgs {
            name: "jump".to_owned(),
            present: true,
            system: true,
            gid: None,
        };
        let checked = group_on(&fake.host, &args, true).unwrap();
        assert_eq!(checked.changes, ["create the group `jump`"]);
        assert_eq!(fake.calls(), "");
        group_on(&fake.host, &args, false).unwrap();
        args.name = "docker".to_owned();
        args.gid = Some(998);
        group_on(&fake.host, &args, false).unwrap();
        args.gid = None;
        assert!(!group_on(&fake.host, &args, false).unwrap().changed);
        args.present = false;
        group_on(&fake.host, &args, false).unwrap();
        assert_eq!(
            fake.calls(),
            "groupadd --system jump\ngroupmod --gid 998 docker\ngroupdel docker\n"
        );
    }

    #[test]
    fn users_change_only_what_differs() {
        let fake = Fake::new(PASSWD, GROUP);
        let mut args = user("ops");
        args.groups = Some(vec!["sudo".to_owned(), "docker".to_owned()]);
        args.append = true;
        args.shell = Some("/bin/bash".to_owned());
        args.password = Some("$6$new".to_owned());
        let outcome = user_on(&fake.host, &args, false).unwrap();
        assert_eq!(
            outcome.changes,
            [
                "add to the groups `docker`",
                "change the shell (/bin/sh -> /bin/bash)",
                "set the password"
            ]
        );
        assert_eq!(
            fake.calls(),
            "usermod --append --groups docker --shell /bin/bash ops\nchpasswd --encrypted\n"
        );
        assert_eq!(fake.stdin(), "ops:$6$new\n");
        args.append = false;
        args.groups = Some(vec!["sudo".to_owned()]);
        args.shell = None;
        args.password = Some("$6$old".to_owned());
        let exact = user_on(&fake.host, &args, true).unwrap();
        assert_eq!(exact.changes, ["remove from the groups `adm`"]);
        let mut fresh = user("meili");
        fresh.system = true;
        fresh.create_home = false;
        fresh.shell = Some("/usr/sbin/nologin".to_owned());
        fresh.home = Some("/var/lib/meili".to_owned());
        user_on(&fake.host, &fresh, false).unwrap();
        assert!(fake.calls().ends_with(
            "useradd --system --shell /usr/sbin/nologin --home-dir /var/lib/meili --no-create-home meili\n"
        ));
        let mut missing = user("ops");
        missing.groups = Some(vec!["nope".to_owned()]);
        assert_eq!(
            user_on(&fake.host, &missing, false).unwrap_err(),
            "the group `nope` does not exist"
        );
        assert!(user_on(&fake.host, &missing, true).unwrap().changed);
    }

    fn key_args_for(dir: &Path, keys: &[&str]) -> (Fake, KeyArgs) {
        let home = dir.join("home/ops");
        std::fs::create_dir_all(&home).unwrap();
        let uid = std::fs::metadata(dir)
            .map(|meta| std::os::unix::fs::MetadataExt::uid(&meta))
            .unwrap();
        let gid = std::fs::metadata(dir)
            .map(|meta| std::os::unix::fs::MetadataExt::gid(&meta))
            .unwrap();
        let fake = Fake::new(
            &format!("ops:x:{uid}:{gid}::{}:/bin/sh\n", home.display()),
            GROUP,
        );
        let args = KeyArgs {
            user: "ops".to_owned(),
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            options: None,
            present: true,
            exclusive: false,
            manage_dir: true,
        };
        (fake, args)
    }

    #[test]
    fn authorized_keys_are_added_updated_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (fake, mut args) = key_args_for(dir.path(), &["ssh-ed25519 AAAAone jan@laptop"]);
        let file = dir.path().join("home/ops/.ssh/authorized_keys");
        let first = authorized_key_on(&fake.host, &args, false).unwrap();
        assert_eq!(first.changes, ["add `ssh-ed25519 jan@laptop`"]);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "ssh-ed25519 AAAAone jan@laptop\n"
        );
        assert!(!authorized_key_on(&fake.host, &args, false).unwrap().changed);
        std::fs::write(
            &file,
            "# keep\nssh-rsa AAAAold old@box\nssh-ed25519 AAAAone jan@laptop\n",
        )
        .unwrap();
        args.options = Some("no-agent-forwarding".to_owned());
        let updated = authorized_key_on(&fake.host, &args, false).unwrap();
        assert_eq!(updated.changes, ["update `ssh-ed25519 jan@laptop`"]);
        args.exclusive = true;
        let exclusive = authorized_key_on(&fake.host, &args, false).unwrap();
        assert_eq!(exclusive.changes, ["remove `ssh-rsa old@box`"]);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "# keep\nno-agent-forwarding ssh-ed25519 AAAAone jan@laptop\n"
        );
        args.present = false;
        let removed = authorized_key_on(&fake.host, &args, false).unwrap();
        assert_eq!(removed.changes, ["remove `ssh-ed25519 jan@laptop`"]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# keep\n");
        args.user = "nobody".to_owned();
        assert!(
            authorized_key_on(&fake.host, &args, true)
                .unwrap()
                .skipped
                .is_some()
        );
        let _ = Data::Null;
    }

    #[test]
    fn reads_arguments() {
        let parse = |module: &str, yaml: &str| {
            let node = ember_yaml::load(yaml, "t.yml").unwrap();
            match module {
                "user" => user_args(&node).map(|_| ()),
                "group" => group_args(&node).map(|_| ()),
                _ => key_args(&node).map(|_| ()),
            }
            .map_err(|error| error.to_string())
        };
        assert!(parse("user", "name: ops\ngroups: sudo, adm\nshell: /bin/bash\n").is_ok());
        for (module, yaml, message) in [
            (
                "user",
                "name: ops\npassword: hunter2\n",
                "`password` must be a crypt hash",
            ),
            (
                "user",
                "name: ops\npassword: $6$abc\n",
                "`password` must come from a secret value",
            ),
            (
                "user",
                "name: ops\nshell: bash\n",
                "`shell` must be absolute",
            ),
            ("user", "name: -rf\n", "is not a valid account name"),
            (
                "user",
                "name: ops\nupdate_password: on_create\n",
                "`user` has no argument `update_password`",
            ),
            (
                "group",
                "name: jump\nstate: gone\n",
                "`state` cannot be `gone`",
            ),
            (
                "key",
                "user: ops\nkey: https://github.com/jan.keys\n",
                "not a URL",
            ),
            ("key", "user: ops\nkey: hello\n", "not a public key"),
        ] {
            let error = parse(module, yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }
}
