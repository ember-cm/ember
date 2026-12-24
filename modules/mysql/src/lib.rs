mod client;
mod db;
mod grants;
mod password;
mod plan;
mod user;

use ember_module::{Error, Outcome, Package, Problem, Result, Value, kept};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Present,
    Absent,
}

#[derive(Deserialize)]
struct Login {
    login_user: String,
    login_password: Option<String>,
    login_host: String,
    login_port: u16,
    login_unix_socket: String,
}

fn login_problems(args: &Value) -> Vec<Problem> {
    match args.get("login_port") {
        Some(Value::Int(port)) if u16::try_from(*port).is_err() || *port == 0 => {
            vec![Problem::new(
                "login_port",
                format!("`{port}` is not a port"),
            )]
        }
        _ => Vec::new(),
    }
}

struct Mysql;

impl Package for Mysql {
    fn validate(module: &str, args: &Value) -> Vec<Problem> {
        let mut problems = login_problems(args);
        problems.extend(match module {
            "user" => user::validate(args),
            "db" => db::validate(args),
            _ => Vec::new(),
        });
        problems
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        let login: Login = ember_module::from_value(args)?;
        let address = if login.login_host == "localhost" {
            login.login_unix_socket.clone()
        } else {
            format!("{}:{}", login.login_host, login.login_port)
        };
        let login = client::Login {
            address: &address,
            user: &login.login_user,
            password: login.login_password.as_deref(),
        };
        kept(
            &format!("{}@{address}", login.user),
            || client::Client::connect(&login),
            |client| match module {
                "user" => user::run(client, args, check),
                "db" => db::run(client, args, check),
                other => Err(Error::failed(format!(
                    "the mysql package has no module `{other}`"
                ))),
            },
        )
    }
}

ember_module::package!(Mysql);
