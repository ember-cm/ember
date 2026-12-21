mod render;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ember_inventory::Inventory;
use ember_model::{Map, Node, Value};

#[derive(Parser)]
#[command(
    name = "ember",
    version,
    about = "A fast configuration management tool"
)]
struct Cli {
    #[arg(short, long, global = true, default_value = "inventory/hosts.yml")]
    inventory: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the merged variables of a host
    Vars {
        #[arg(long)]
        host: String,
    },
    /// Show a variable of a host and where each part of it comes from
    Explain {
        /// Variable name; use dots for nested values, such as app.port or users.0
        name: String,
        #[arg(long)]
        host: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Vars { host } => host_vars(&cli.inventory, &host).map(|vars| {
            render::map(&vars)
                .into_iter()
                .map(|line| line.text)
                .collect::<Vec<_>>()
        }),
        Command::Explain { name, host } => {
            host_vars(&cli.inventory, &host).and_then(|vars| explain(&vars, &name, &host))
        }
    };
    match result {
        Ok(lines) => {
            let mut out = std::io::stdout().lock();
            for line in lines {
                if writeln!(out, "{line}").is_err() {
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn host_vars(inventory: &Path, host: &str) -> Result<Map, String> {
    let inventory = Inventory::load(inventory).map_err(|error| error.to_string())?;
    if inventory.host(host).is_none() {
        return Err(format!("host `{host}` is not in the inventory"));
    }
    inventory
        .layers(host)
        .and_then(ember_vars::merge)
        .map_err(|error| error.to_string())
}

fn explain(vars: &Map, name: &str, host: &str) -> Result<Vec<String>, String> {
    let node =
        lookup(vars, name).ok_or_else(|| format!("`{name}` is not defined for host `{host}`"))?;
    let mut lines = Vec::new();
    render::entry(&mut lines, name, node);
    let width = lines
        .iter()
        .map(|line| line.text.chars().count())
        .max()
        .unwrap_or_default();
    Ok(lines
        .into_iter()
        .map(|line| match line.origin {
            Some(origin) => format!("{:<width$}  # {origin}", line.text),
            None => line.text,
        })
        .collect())
}

fn lookup<'a>(vars: &'a Map, name: &str) -> Option<&'a Node> {
    let mut parts = name.split('.');
    let mut node = vars.get(parts.next()?)?;
    for part in parts {
        node = match &node.value {
            Value::Map(entries) => entries.get(part)?,
            Value::List(items) => items.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(node)
}
