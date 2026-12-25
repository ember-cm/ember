mod builtins;
mod connection;
mod console;
mod data;
mod destination;
#[cfg(test)]
mod docs;
mod external;
mod packages;
mod plan;
mod project;
mod report;
mod run;
mod scope;
mod secrets;
mod show;
mod transfer;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ember_inventory::Inventory;
use ember_model::{Map, Node, Value};
use ember_playbook::{Play, Playbook};
use ember_template::Templar;

#[derive(Parser)]
#[command(
    name = "ember",
    version,
    about = "A fast configuration management tool"
)]
struct Cli {
    /// The inventory file, or a directory holding hosts.yml
    #[arg(short, long, global = true, default_value = "inventory/hosts.yml")]
    inventory: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args)]
struct Select {
    /// Only these hosts and groups, separated by commas
    #[arg(short, long, value_delimiter = ',')]
    limit: Vec<String>,
    /// Only tasks with one of these tags, separated by commas
    #[arg(short, long, value_delimiter = ',')]
    tags: Vec<String>,
    /// Leave out tasks with one of these tags, separated by commas
    #[arg(long, value_delimiter = ',')]
    skip_tags: Vec<String>,
    /// Leave out the tasks before the first one with this name
    #[arg(long, value_name = "NAME")]
    start_at_task: Option<String>,
}

impl Select {
    fn selection(self) -> plan::Selection {
        plan::Selection {
            limit: self
                .limit
                .iter()
                .flat_map(|pattern| pattern.split(':'))
                .filter(|pattern| !pattern.is_empty())
                .map(str::to_owned)
                .collect(),
            tags: self.tags,
            skip_tags: self.skip_tags,
            start_at: self.start_at_task,
        }
    }
}

#[derive(Subcommand)]
enum SecretsAction {
    /// Make a new project key and write it to ember.yml, encrypted for these recipients
    Init {
        /// An age recipient: a post-quantum key such as `age1pq1…`, or one from age-plugin-yubikey
        #[arg(short, long = "recipient", required = true)]
        recipients: Vec<String>,
    },
    /// Show who can open the project key, or encrypt it again for exactly these recipients
    Recipients {
        /// An age recipient: a post-quantum key such as `age1pq1…`, or one from age-plugin-yubikey
        #[arg(short, long = "recipient")]
        recipients: Vec<String>,
    },
}

#[derive(Subcommand)]
enum PackageAction {
    /// Fill the generated sections of a package's README.md from its module.yml
    Docs {
        /// The package directory, with module.yml and README.md
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Only report whether README.md is up to date, without writing it
        #[arg(long)]
        check: bool,
    },
}

#[derive(Subcommand)]
enum Command {
    /// Show the merged variables of a host
    Vars {
        #[command(flatten)]
        target: Target,
        /// Render templates in the values; secrets stay hidden
        #[arg(long)]
        render: bool,
    },
    /// Check a playbook against the inventory without touching any host
    Check {
        /// The playbook to check
        playbook: PathBuf,
        #[command(flatten)]
        select: Select,
        /// Open the project key and check with the decrypted values too
        #[arg(long)]
        unlock: bool,
    },
    /// Check a playbook, then run it on its hosts
    Run {
        /// The playbook to run
        playbook: PathBuf,
        #[command(flatten)]
        select: Select,
        /// Read the hosts and report what would change, without changing anything
        #[arg(long)]
        check: bool,
        /// Show the content changes of files
        #[arg(long)]
        diff: bool,
        /// Check first, show what would change, and apply only after you confirm
        #[arg(long, conflicts_with = "check")]
        confirm: bool,
        /// Ask before each task whether to run it
        #[arg(long, conflicts_with = "confirm")]
        step: bool,
        /// Show every task and item with its time and output (-v), and all of the output (-vv)
        #[arg(short, long, action = clap::ArgAction::Count)]
        verbose: u8,
        /// When to color the output
        #[arg(long, value_enum, default_value_t = console::Color::Auto)]
        color: console::Color,
    },
    /// Start a project: write ember.yml with a new project id
    Init {
        /// The project's root directory
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// Encrypt a value read from the terminal or stdin and print it as an `!encrypted` value
    Encrypt {
        /// Encrypt these environment variables instead, each as a `NAME: !encrypted …` line
        #[arg(long, value_delimiter = ',')]
        env: Vec<String>,
    },
    /// Set up the project key that encrypted values belong to, and choose who can open it
    Secrets {
        #[command(subcommand)]
        action: SecretsAction,
    },
    /// Fetch the packages that ember.yml takes from a source, show what they may do, and pin them in ember.lock
    Update {
        /// Only these namespaces; all packages with a source when left out
        names: Vec<String>,
    },
    /// Work on a package of modules
    Package {
        #[command(subcommand)]
        action: PackageAction,
    },
    /// Connect to hosts, start the agent on each and run a command
    Ping {
        /// Hosts or groups
        #[arg(required = true)]
        hosts: Vec<String>,
    },
    /// Show a variable of a host and where each part of it comes from
    Explain {
        /// Variable name; use dots for nested values, such as app.port or users.0
        name: String,
        #[command(flatten)]
        target: Target,
    },
}

#[derive(clap::Args)]
struct Target {
    /// The host
    #[arg(long)]
    host: String,
    /// Include the variables of the play that runs on the host
    #[arg(long)]
    playbook: Option<PathBuf>,
    /// Name of the play, when several plays of the playbook run on the host
    #[arg(long, requires = "playbook")]
    play: Option<String>,
    /// Include the defaults and variables of this role of the play
    #[arg(long, requires = "playbook")]
    role: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Vars { target, render } => {
            host_vars(&cli.inventory, &target).and_then(|(vars, builtins)| {
                if render {
                    rendered(vars, builtins)
                } else {
                    Ok(lines(&vars))
                }
            })
        }
        Command::Check {
            playbook,
            select,
            unlock,
        } => check(&cli.inventory, &playbook, &select.selection(), unlock),
        Command::Run {
            playbook,
            select,
            check,
            diff,
            confirm,
            step,
            verbose,
            color,
        } => {
            console::init(color, verbose);
            let selection = select.selection();
            planned(&cli.inventory, &playbook, &selection, None).and_then(|plan| {
                let agents = agents()?;
                let plan = opened(&cli.inventory, &playbook, &selection, plan)?;
                run::run(
                    &plan,
                    &agents,
                    run::Options {
                        check,
                        diff,
                        confirm,
                        step,
                        ..run::Options::default()
                    },
                )
                .map(|()| Vec::new())
            })
        }
        Command::Init { dir } => project::init(&dir),
        Command::Encrypt { env } => encrypt(&env),
        Command::Secrets { action } => secrets_command(action),
        Command::Update { names } => std::env::current_dir()
            .map_err(|error| format!("cannot read the current directory: {error}"))
            .and_then(|dir| project::locate(&dir))
            .and_then(|root| packages::update(&root, &names)),
        Command::Package {
            action: PackageAction::Docs { dir, check },
        } => packages::docs(&dir, check),
        Command::Ping { hosts } => ping(&cli.inventory, &hosts),
        Command::Explain { name, target } => host_vars(&cli.inventory, &target)
            .and_then(|(vars, _)| explain(&vars, &name, &target.host)),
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

fn lines(vars: &Map) -> Vec<String> {
    ember_yaml::write::map(vars)
        .into_iter()
        .map(|line| line.text)
        .collect()
}

fn rendered(vars: Map, builtins: Map) -> Result<Vec<String>, String> {
    let mut scope = vars.clone();
    scope.extend(builtins);
    let templar = Templar::new(&scope);
    let mut out = Map::new();
    let mut errors = Vec::new();
    for (name, node) in vars {
        match templar.variable(&name, &node.origin) {
            Ok(Some(value)) => {
                out.insert(name, value);
            }
            Ok(None) => {}
            Err(error) => {
                errors.push(format!("`{name}` could not be rendered: {error}"));
                out.insert(name, node);
            }
        }
    }
    let shown = lines(&out);
    if errors.is_empty() {
        return Ok(shown);
    }
    let mut stdout = std::io::stdout().lock();
    for line in shown {
        let _ = writeln!(stdout, "{line}");
    }
    Err(errors.join("\nerror: "))
}

fn load_inventory(given: &Path) -> Result<Inventory, String> {
    let path = if given.is_dir() {
        given.join("hosts.yml")
    } else {
        given.to_path_buf()
    };
    let path = path
        .canonicalize()
        .map_err(|error| format!("cannot read the inventory `{}`: {error}", path.display()))?;
    let project = path.parent().and_then(|dir| project::locate(dir).ok());
    Inventory::load_in(&path, project.as_deref()).map_err(|error| error.to_string())
}

fn host_vars(inventory: &Path, target: &Target) -> Result<(Map, Map), String> {
    let host = target.host.as_str();
    let inventory = load_inventory(inventory)?;
    if inventory.host(host).is_none() {
        return Err(format!("host `{host}` is not in the inventory"));
    }
    let builtins = builtins::for_host(&inventory, host, target.playbook.as_deref());
    let Some(path) = &target.playbook else {
        return scope::inventory_vars(&inventory, host).map(|vars| (vars, builtins));
    };
    let playbook = ember_playbook::load(path).map_err(|error| error.to_string())?;
    let play = select_play(&playbook, &inventory, host, target.play.as_deref(), path)?;
    scope::play_vars(&inventory, host, play, target.role.as_deref()).map(|vars| (vars, builtins))
}

fn select_play<'a>(
    playbook: &'a Playbook,
    inventory: &Inventory,
    host: &str,
    wanted: Option<&str>,
    path: &Path,
) -> Result<&'a Play, String> {
    let shown = path.display();
    let candidates: Vec<&Play> = playbook
        .plays
        .iter()
        .filter(|play| inventory.matching(&play.hosts).contains(&host))
        .filter(|play| wanted.is_none_or(|name| play.name.as_deref() == Some(name)))
        .collect();
    match candidates.as_slice() {
        [play] => Ok(play),
        [] => Err(match wanted {
            Some(name) => format!("no play named `{name}` in `{shown}` runs on host `{host}`"),
            None => format!("no play in `{shown}` runs on host `{host}`"),
        }),
        plays => {
            let names: Vec<String> = plays
                .iter()
                .map(|play| play.name.clone().unwrap_or_else(|| play.origin.to_string()))
                .collect();
            Err(format!(
                "several plays in `{shown}` run on host `{host}`: {}\n  hint: choose one with --play <name>",
                names.join(", ")
            ))
        }
    }
}

fn explain(vars: &Map, name: &str, host: &str) -> Result<Vec<String>, String> {
    let node =
        lookup(vars, name).ok_or_else(|| format!("`{name}` is not defined for host `{host}`"))?;
    let mut lines = Vec::new();
    ember_yaml::write::entry(&mut lines, name, node);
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

fn agents() -> Result<connection::Agents, String> {
    let dir = match std::env::var_os("EMBER_AGENT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_exe()
            .map_err(|error| format!("cannot find the ember executable: {error}"))?
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default(),
    };
    connection::Agents::load(&dir).map_err(|error| {
        format!("{error}\n  hint: put ember-agent-<arch> next to ember or set EMBER_AGENT_DIR")
    })
}

fn ping(inventory: &Path, patterns: &[String]) -> Result<Vec<String>, String> {
    let inventory = load_inventory(inventory)?;
    let unknown = inventory.unknown(patterns);
    if !unknown.is_empty() {
        return Err(unknown
            .into_iter()
            .map(|(name, near)| plan::pattern_problem(&format!("`{name}`"), near))
            .collect::<Vec<_>>()
            .join("\nerror: "));
    }
    let hosts = inventory.matching(patterns);
    if hosts.is_empty() {
        return Err(format!("no hosts match {}", patterns.join(" ")));
    }
    let mut destinations = Vec::new();
    let mut problems = Vec::new();
    for host in &hosts {
        match destination::for_host(&inventory, host) {
            Ok(destination) => destinations.push((*host, connection::Transport::to(destination))),
            Err(message) => problems.push(message),
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("\nerror: "));
    }
    let agents = agents()?;
    connection::open_jumps(destinations.iter().map(|(_, transport)| transport));
    let results: Vec<Result<String, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = destinations
            .into_iter()
            .map(|(host, transport)| {
                let agents = &agents;
                scope.spawn(move || ping_host(host, &transport, agents))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err("the connection thread failed".to_owned()))
            })
            .collect()
    });
    let mut lines = Vec::new();
    let mut failed = Vec::new();
    for result in results {
        match result {
            Ok(line) => lines.push(line),
            Err(message) => failed.push(message),
        }
    }
    if failed.is_empty() {
        return Ok(lines);
    }
    let mut out = std::io::stdout().lock();
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
    Err(failed.join("\nerror: "))
}

fn ping_host(
    host: &str,
    transport: &connection::Transport,
    agents: &connection::Agents,
) -> Result<String, String> {
    let started = std::time::Instant::now();
    let mut agent = connection::Connection::open(transport, agents)?;
    let connected = started.elapsed();
    let args = ember_modules::command::Args {
        argv: vec!["true".to_owned()],
        ..ember_modules::command::Args::default()
    };
    let request = ember_protocol::Request::Module {
        name: ember_modules::command::NAME.to_owned(),
        args: ember_protocol::to_body(&args).map_err(|error| error.to_string())?,
        check: false,
        timeout: None,
    };
    let reply = agent
        .call(&request)
        .map_err(|error| format!("{host}: {error}"))?
        .map_err(|failure| format!("{host}: {}", failure.message))?;
    let total = started.elapsed();
    let version = agent.hello.version.clone();
    let uploaded = agent.uploaded;
    agent.close().map_err(|error| format!("{host}: {error}"))?;
    if reply.failed {
        return Err(format!("{host}: `true` failed on the host"));
    }
    Ok(format!(
        "{host}: ok, agent {version}{}, connected in {} ms, first command after {} ms",
        if uploaded { " (uploaded)" } else { "" },
        connected.as_millis(),
        total.as_millis()
    ))
}

const TERMINAL: secrets::Terminal = secrets::Terminal {
    tell: console::tell,
    line: console::line,
    hidden: console::hidden,
};

fn encrypt(names: &[String]) -> Result<Vec<String>, String> {
    let settings = project::here()?.secrets.ok_or_else(no_secrets)?;
    let mut values = Vec::new();
    for name in names {
        match std::env::var(name) {
            Ok(value) if !value.is_empty() => values.push((Some(name), value)),
            Ok(_) => return Err(format!("the environment variable `{name}` is empty")),
            Err(_) => return Err(format!("the environment variable `{name}` is not set")),
        }
    }
    if names.is_empty() {
        let value = console::value("value to encrypt: ")?;
        if value.is_empty() {
            return Err("the value is empty".to_owned());
        }
        values.push((None, value));
    }
    let unlocked = secrets::unlock(&settings, TERMINAL)?;
    values
        .iter()
        .map(|(name, value)| {
            let sealed = unlocked.encrypt(value)?;
            Ok(match name {
                Some(name) => format!("{name}: !encrypted {sealed}"),
                None => format!("!encrypted {sealed}"),
            })
        })
        .collect()
}

fn no_secrets() -> String {
    format!(
        "{} has no `secrets`\n  hint: set up the project key with `ember secrets init`",
        project::FILE
    )
}

fn secrets_command(action: SecretsAction) -> Result<Vec<String>, String> {
    let project = project::here()?;
    let path = project.root.join(project::FILE);
    let (settings, done) = match (action, project.secrets) {
        (SecretsAction::Init { .. }, Some(_)) => {
            return Err(format!(
                "{} already has a project key\n  hint: `ember secrets recipients` changes who can open it",
                path.display()
            ));
        }
        (SecretsAction::Init { recipients }, None) => {
            let settings = secrets::init(&recipients, TERMINAL)?;
            let done = format!(
                "wrote a new project key to {}; commit it, then encrypt values with `ember encrypt`",
                path.display()
            );
            (settings, done)
        }
        (SecretsAction::Recipients { .. }, None) => return Err(no_secrets()),
        (SecretsAction::Recipients { recipients }, Some(current)) if recipients.is_empty() => {
            return Ok(current.recipients);
        }
        (SecretsAction::Recipients { recipients }, Some(current)) => {
            let settings = secrets::reseal(&current, &recipients, TERMINAL)?;
            let done = format!(
                "the project key now opens with {} recipient(s); commit {}",
                recipients.len(),
                project::FILE
            );
            (settings, done)
        }
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    project::replace(
        &path,
        &secrets::replace_block(&text, &secrets::block(&settings)),
    )?;
    Ok(vec![done])
}

fn planned(
    inventory: &Path,
    playbook: &Path,
    selection: &plan::Selection,
    unlocked: Option<&secrets::Unlocked>,
) -> Result<plan::Plan, String> {
    let project = project::find(playbook)?;
    let inventory = load_inventory(inventory)?;
    plan::build(&inventory, playbook, project, selection, unlocked).map_err(|problems| {
        let messages = problems.messages();
        let count = messages.len();
        format!(
            "{}\n{count} problem{} found; nothing was run",
            messages.join("\nerror: "),
            if count == 1 { "" } else { "s" }
        )
    })
}

fn opened(
    inventory: &Path,
    playbook: &Path,
    selection: &plan::Selection,
    plan: plan::Plan,
) -> Result<plan::Plan, String> {
    if !plan.encrypted {
        return Ok(plan);
    }
    let settings = plan.project.secrets.as_ref().ok_or_else(no_secrets)?;
    let unlocked = secrets::unlock(settings, TERMINAL)?;
    planned(inventory, playbook, selection, Some(&unlocked))
}

fn check(
    inventory: &Path,
    playbook: &Path,
    selection: &plan::Selection,
    unlock: bool,
) -> Result<Vec<String>, String> {
    let mut plan = planned(inventory, playbook, selection, None)?;
    if unlock {
        plan = opened(inventory, playbook, selection, plan)?;
    }
    let hosts: usize = plan.plays.iter().map(|play| play.hosts.len()).sum();
    Ok(vec![format!(
        "{}: ok, {} plays, {} tasks, {} hosts",
        playbook.display(),
        plan.plays.len(),
        plan.tasks(),
        hosts
    )])
}
