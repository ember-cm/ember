wit_bindgen::generate!({ path: "../../wit", world: "module" });

use ember::module::host;
use ember::module::types::Atom;

struct Probe;

fn has_key(args: &Value, name: &str) -> bool {
    args.iter().any(|atom| matches!(atom, Atom::Key(key) if key == name))
}

impl Guest for Probe {
    fn validate(module: String, args: Value) -> Vec<Problem> {
        match module.as_str() {
            "spin" => loop {
                std::hint::spin_loop();
            },
            "reach" => {
                let error = host::read_file("/etc/hostname").err().unwrap_or_default();
                vec![Problem { field: String::new(), message: error, hint: None }]
            }
            _ if has_key(&args, "fail") => vec![Problem {
                field: "fail".into(),
                message: "`fail` is set".into(),
                hint: Some("remove it".into()),
            }],
            _ => Vec::new(),
        }
    }

    fn run(_module: String, args: Value, _check: bool) -> Result<Outcome, String> {
        Ok(Outcome { changed: false, skipped: None, changes: Vec::new(), data: args })
    }
}

export!(Probe);
