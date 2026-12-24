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
    login_unix_socket: String,
}

struct Mysql;

impl Package for Mysql {
    fn validate(module: &str, args: &Value) -> Vec<Problem> {
        match module {
            "user" => user::validate(args),
            "db" => db::validate(args),
            _ => Vec::new(),
        }
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        let login: Login = ember_module::from_value(args)?;
        let socket = login.login_unix_socket;
        kept(
            &socket,
            || client::Client::connect(&socket),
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
