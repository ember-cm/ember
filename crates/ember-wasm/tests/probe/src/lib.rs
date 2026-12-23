wit_bindgen::generate!({ path: "../../wit", world: "module" });

use ember::module::host::{self, Error};
use ember::module::types::{Atom, Change, Effect, Part, Skip};

struct Probe;

thread_local! {
    static KEPT: std::cell::RefCell<Option<host::Connection>> = const { std::cell::RefCell::new(None) };
}

fn exchange(connection: &host::Connection, args: &Value) -> Result<Outcome, Error> {
    connection.write(text(args, "send").as_bytes())?;
    let reply = connection.read(1024)?;
    Ok(Outcome {
        changed: false,
        skipped: None,
        changes: Vec::new(),
        data: data(vec![("reply", Atom::Text(String::from_utf8_lossy(&reply).into_owned()))]),
    })
}

fn talk(args: &Value) -> Result<Outcome, Error> {
    let connection = host::connect(&text(args, "address"))?;
    let outcome = exchange(&connection, args)?;
    KEPT.with(|kept| *kept.borrow_mut() = Some(connection));
    Ok(outcome)
}

fn again(args: &Value) -> Result<Outcome, Error> {
    KEPT.with(|kept| match &*kept.borrow() {
        Some(connection) => exchange(connection, args),
        None => Err(Error::Failed("no kept connection".into())),
    })
}

fn has_key(args: &Value, name: &str) -> bool {
    args.iter().any(|atom| matches!(atom, Atom::Key(key) if key == name))
}

fn text(args: &Value, name: &str) -> String {
    let mut atoms = args.iter();
    while let Some(atom) = atoms.next() {
        if matches!(atom, Atom::Key(key) if key == name) {
            if let Some(Atom::Text(value)) = atoms.next() {
                return value.clone();
            }
        }
    }
    String::new()
}

fn texts(args: &Value, name: &str) -> Vec<String> {
    let mut atoms = args.iter();
    while let Some(atom) = atoms.next() {
        if matches!(atom, Atom::Key(key) if key == name) {
            if let Some(Atom::List(count)) = atoms.next() {
                return atoms
                    .by_ref()
                    .take(*count as usize)
                    .filter_map(|atom| match atom {
                        Atom::Text(value) => Some(value.clone()),
                        _ => None,
                    })
                    .collect();
            }
        }
    }
    Vec::new()
}

fn data(entries: Vec<(&str, Atom)>) -> Value {
    let mut out = vec![Atom::Map(entries.len() as u32)];
    for (key, value) in entries {
        out.push(Atom::Key(key.to_owned()));
        out.push(value);
    }
    out
}

fn settle(result: Result<Outcome, Error>) -> Result<Outcome, String> {
    match result {
        Ok(outcome) => Ok(outcome),
        Err(Error::Unknown(reason)) => Ok(Outcome {
            changed: false,
            skipped: Some(Skip::Unknown(vec![Part::Plain(reason)])),
            changes: Vec::new(),
            data: data(Vec::new()),
        }),
        Err(Error::Failed(message)) => Err(message),
    }
}

fn files(args: &Value) -> Result<Outcome, Error> {
    let path = text(args, "path");
    let content = text(args, "content");
    let before = host::read_file(&path)?;
    if before.as_deref() == Some(content.as_bytes()) {
        return Ok(Outcome { changed: false, skipped: None, changes: Vec::new(), data: data(Vec::new()) });
    }
    host::write_file(&path, content.as_bytes(), Some(0o640))?;
    let shown = before.map_or(Atom::Null, |bytes| Atom::Text(String::from_utf8_lossy(&bytes).into_owned()));
    Ok(Outcome {
        changed: true,
        skipped: None,
        changes: vec![Change { effect: Effect::Update, verb: "write".into(), text: vec![Part::Path(path)] }],
        data: data(vec![("before", shown)]),
    })
}

fn exec(args: &Value) -> Result<Outcome, Error> {
    let ran = host::run(&texts(args, "argv"), None)?;
    Ok(Outcome {
        changed: false,
        skipped: None,
        changes: Vec::new(),
        data: data(vec![
            ("code", Atom::Integer(ran.code.into())),
            ("stdout", Atom::Text(String::from_utf8_lossy(&ran.stdout).into_owned())),
        ]),
    })
}

fn api(args: &Value) -> Result<Outcome, Error> {
    let answer = host::api(&text(args, "socket"), &text(args, "method"), "/version", &[], &[])?;
    Ok(Outcome {
        changed: false,
        skipped: None,
        changes: Vec::new(),
        data: data(vec![
            ("status", Atom::Integer(answer.status.into())),
            ("body", Atom::Text(String::from_utf8_lossy(&answer.body).into_owned())),
        ]),
    })
}

impl Guest for Probe {
    fn validate(module: String, args: Value) -> Vec<Problem> {
        match module.as_str() {
            "spin" => loop {
                std::hint::spin_loop();
            },
            "reach" => {
                let message = match host::read_file("/etc/hostname") {
                    Err(Error::Failed(message) | Error::Unknown(message)) => message,
                    Ok(_) => "read".into(),
                };
                vec![Problem { field: String::new(), message, hint: None }]
            }
            _ if has_key(&args, "fail") => vec![Problem {
                field: "fail".into(),
                message: "`fail` is set".into(),
                hint: Some("remove it".into()),
            }],
            _ => Vec::new(),
        }
    }

    fn run(module: String, args: Value, _check: bool) -> Result<Outcome, String> {
        match module.as_str() {
            "files" => settle(files(&args)),
            "exec" => settle(exec(&args)),
            "api" => settle(api(&args)),
            "talk" => settle(talk(&args)),
            "again" => settle(again(&args)),
            "trap" => panic!("probe trapped"),
            _ => Ok(Outcome { changed: false, skipped: None, changes: Vec::new(), data: args }),
        }
    }
}

export!(Probe);
