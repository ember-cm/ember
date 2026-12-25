use ember_module::{
    Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value, read, run,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Args {
    repo: String,
    dest: String,
    version: Option<String>,
    remote: String,
    update: bool,
    force: bool,
    depth: Option<i64>,
    recursive: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Branch(String),
    Tag(String),
    Commit(String),
    Head,
}

fn git(argv: &[&str]) -> Result<String> {
    let mut full = vec!["git"];
    full.extend_from_slice(argv);
    let ran = run(&full, None)?;
    if ran.code == 0 {
        return Ok(String::from_utf8_lossy(&ran.stdout).trim().to_owned());
    }
    let stderr = String::from_utf8_lossy(&ran.stderr);
    let last = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    let shown: Vec<&str> = full.iter().take(4).copied().collect();
    Err(Error::failed(format!(
        "`{}` failed with exit code {}: {}",
        shown.join(" "),
        ran.code,
        last.trim()
    )))
}

fn commit_like(version: &str) -> bool {
    (7..=40).contains(&version.len()) && version.chars().all(|c| c.is_ascii_hexdigit())
}

fn refs(listing: &str) -> Vec<(&str, &str)> {
    listing
        .lines()
        .filter_map(|line| {
            let (sha, name) = line.split_once('\t')?;
            Some((sha.trim(), name.trim()))
        })
        .collect()
}

fn resolve(args: &Args) -> Result<(Target, String)> {
    let listing = git(&["ls-remote", &args.repo])?;
    let found = refs(&listing);
    let lookup = |name: &str| {
        found
            .iter()
            .find(|(_, listed)| *listed == name)
            .map(|(sha, _)| (*sha).to_owned())
    };
    match args.version.as_deref() {
        None | Some("HEAD") => lookup("HEAD")
            .map(|sha| (Target::Head, sha))
            .ok_or_else(|| Error::failed(format!("`{}` has no HEAD", args.repo))),
        Some(version) => {
            if let Some(sha) = lookup(&format!("refs/heads/{version}")) {
                return Ok((Target::Branch(version.to_owned()), sha));
            }
            let tag = format!("refs/tags/{version}");
            if let Some(sha) = lookup(&format!("{tag}^{{}}")).or_else(|| lookup(&tag)) {
                return Ok((Target::Tag(version.to_owned()), sha));
            }
            if commit_like(version) {
                return Ok((
                    Target::Commit(version.to_lowercase()),
                    version.to_lowercase(),
                ));
            }
            Err(Error::failed(format!(
                "`{}` has no branch or tag `{version}`",
                args.repo
            )))
        }
    }
}

fn same_commit(current: &str, wanted: &str) -> bool {
    !wanted.is_empty() && current.starts_with(wanted)
}

fn depth(args: &Args) -> Option<String> {
    args.depth.map(|depth| format!("--depth={depth}"))
}

fn clone(args: &Args, target: &Target) -> Result<()> {
    let depth = depth(args);
    let mut argv = vec!["clone", "--origin", args.remote.as_str()];
    if let Some(depth) = &depth {
        argv.push(depth);
    }
    if let Target::Branch(name) | Target::Tag(name) = target {
        argv.extend(["--branch", name.as_str()]);
    }
    argv.extend(["--", args.repo.as_str(), args.dest.as_str()]);
    git(&argv)?;
    if let Target::Commit(sha) = target {
        git(&["-C", &args.dest, "checkout", "--detach", sha])?;
    }
    Ok(())
}

fn checkout(args: &Args, target: &Target, sha: &str) -> Result<()> {
    let dest = args.dest.as_str();
    let depth = depth(args);
    let mut fetch = vec![
        "-C",
        dest,
        "fetch",
        "--tags",
        "--force",
        args.remote.as_str(),
    ];
    if let Some(depth) = &depth {
        fetch.push(depth);
    }
    match target {
        Target::Branch(name) => {
            let spec = format!("+refs/heads/{name}:refs/remotes/{}/{name}", args.remote);
            fetch.push(&spec);
            git(&fetch)?;
            let upstream = format!("{}/{name}", args.remote);
            let mut argv = vec!["-C", dest, "checkout", "-B", name, &upstream];
            if args.force {
                argv.insert(3, "--force");
            }
            git(&argv)?;
        }
        _ => {
            if let Target::Commit(_) = target {
                fetch.push(sha);
            }
            git(&fetch)?;
            let mut argv = vec!["-C", dest, "checkout", "--detach", sha];
            if args.force {
                argv.insert(3, "--force");
            }
            git(&argv)?;
        }
    }
    if args.force {
        git(&["-C", dest, "reset", "--hard"])?;
    }
    Ok(())
}

struct Git;

impl Package for Git {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        let mut problems = Vec::new();
        if args
            .get("depth")
            .and_then(|depth| match depth {
                Value::Int(number) => Some(*number),
                _ => None,
            })
            .is_some_and(|depth| depth < 1)
        {
            problems.push(Problem::new("depth", "`depth` must be at least 1"));
        }
        let remote = args
            .get("remote")
            .and_then(Value::as_str)
            .unwrap_or("origin");
        if remote.is_empty() || remote.contains(|c: char| c.is_whitespace() || c == '/') {
            problems.push(Problem::new(
                "remote",
                "`remote` must be a remote name such as `origin`",
            ));
        }
        if args
            .get("version")
            .and_then(Value::as_str)
            .is_some_and(|version| version.starts_with('-'))
        {
            problems.push(Problem::new("version", "`version` cannot start with `-`"));
        }
        problems
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        if module != "repo" {
            return Err(Error::failed(format!(
                "the git package has no module `{module}`"
            )));
        }
        let args: Args = from_value(args)?;
        let dest = args.dest.as_str();
        let shown = Text::new().path(dest);
        let cloned = read(&format!("{dest}/.git/HEAD"))?.is_some();
        if !cloned {
            let (target, sha) = resolve(&args)?;
            if !check {
                clone(&args, &target)?;
                if args.recursive {
                    git(&["-C", dest, "submodule", "update", "--init", "--recursive"])?;
                }
            }
            let after = if check {
                sha
            } else {
                git(&["-C", dest, "rev-parse", "HEAD"])?
            };
            return Ok(Outcome::unchanged()
                .change(
                    Effect::Add,
                    "clone",
                    Text::new().name(&args.repo).plain(" to ").path(dest),
                )
                .with("before", "")
                .with("after", after)
                .with("remote_url_changed", false));
        }
        let before = git(&["-C", dest, "rev-parse", "HEAD"])?;
        let unchanged = |before: &str| {
            Outcome::unchanged()
                .with("before", before)
                .with("after", before)
                .with("remote_url_changed", false)
        };
        if !args.update {
            return Ok(unchanged(&before));
        }
        let mut outcome = Outcome::unchanged();
        let url = git(&["-C", dest, "remote", "get-url", &args.remote]).ok();
        let url_changed = url.as_deref() != Some(args.repo.as_str());
        if url_changed {
            if !check {
                match url {
                    Some(_) => git(&["-C", dest, "remote", "set-url", &args.remote, &args.repo])?,
                    None => git(&["-C", dest, "remote", "add", &args.remote, &args.repo])?,
                };
            }
            outcome = outcome.change(
                Effect::Update,
                "point",
                Text::new()
                    .plain("remote ")
                    .name(&args.remote)
                    .plain(" at ")
                    .name(&args.repo),
            );
        }
        let (target, sha) = resolve(&args)?;
        let on_branch = match &target {
            Target::Branch(name) => {
                git(&["-C", dest, "rev-parse", "--abbrev-ref", "HEAD"])
                    .ok()
                    .as_deref()
                    == Some(name.as_str())
            }
            _ => true,
        };
        if same_commit(&before, &sha) && on_branch {
            return Ok(outcome
                .with("before", before.as_str())
                .with("after", before.as_str())
                .with("remote_url_changed", url_changed));
        }
        let dirty = git(&["-C", dest, "status", "--porcelain", "--untracked-files=no"])?;
        if !dirty.is_empty() && !args.force {
            return Err(Error::failed(format!(
                "`{dest}` has local changes; set `force: true` to discard them"
            )));
        }
        let after = if check {
            sha.clone()
        } else {
            checkout(&args, &target, &sha)?;
            if args.recursive {
                git(&["-C", dest, "submodule", "update", "--init", "--recursive"])?;
            }
            git(&["-C", dest, "rev-parse", "HEAD"])?
        };
        let short = |sha: &str| sha.chars().take(12).collect::<String>();
        Ok(outcome
            .change(
                Effect::Update,
                "update",
                shown.detail(format!("{} -> {}", short(&before), short(&after))),
            )
            .with("before", before.as_str())
            .with("after", after.as_str())
            .with("remote_url_changed", url_changed))
    }
}

ember_module::package!(Git);

#[cfg(test)]
mod tests {
    use super::{commit_like, refs, same_commit};

    #[test]
    fn remote_listings_are_read() {
        let listing = "abc123\tHEAD\nabc123\trefs/heads/main\ndef456\trefs/tags/v1\n789aaa\trefs/tags/v1^{}\n";
        let found = refs(listing);
        assert_eq!(found.len(), 4);
        assert_eq!(found.get(3), Some(&("789aaa", "refs/tags/v1^{}")));
    }

    #[test]
    fn versions_that_look_like_commits_are_commits() {
        assert!(commit_like("1a2b3c4"));
        assert!(!commit_like("main"));
        assert!(!commit_like("abc"));
        assert!(same_commit("1a2b3c4d5e6f", "1a2b3c4"));
        assert!(!same_commit("1a2b3c4d5e6f", ""));
    }
}
