use ember_module::{Effect, Error, Outcome, Result, Text};

use crate::{Args, Pull, State, docker};

const INSPECT: &str = "{{index .Config.Labels \"com.docker.compose.service\"}} {{.Name}} {{.State.Status}} {{index .Config.Labels \"com.docker.compose.config-hash\"}} {{.Image}} {{.Config.Image}}";

#[derive(Debug, PartialEq, Eq)]
pub struct Container {
    pub service: String,
    pub name: String,
    pub running: bool,
    pub hash: String,
    pub image: String,
    pub tag: String,
}

fn text(stdout: &[u8]) -> String {
    String::from_utf8_lossy(stdout).into_owned()
}

pub fn hashes(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .map(|(service, hash)| (service.to_owned(), hash.trim().to_owned()))
        .collect()
}

pub fn containers(output: &str) -> Vec<Container> {
    output
        .lines()
        .filter_map(
            |line| match line.split_whitespace().collect::<Vec<_>>().as_slice() {
                [service, name, status, hash, image, tag] => Some(Container {
                    service: (*service).to_owned(),
                    name: name.trim_start_matches('/').to_owned(),
                    running: *status == "running",
                    hash: (*hash).to_owned(),
                    image: (*image).to_owned(),
                    tag: (*tag).to_owned(),
                }),
                _ => None,
            },
        )
        .collect()
}

fn current_image(container: &Container) -> Result<bool> {
    let ran = docker(&[
        "docker",
        "image",
        "inspect",
        "--format",
        "{{.Id}}",
        &container.tag,
    ])
    .map_err(|_| Error::unknown(format!("the image `{}` is not on the host", container.tag)))?;
    Ok(text(&ran.stdout).trim() == container.image)
}

fn named(kind: &str, name: &str) -> Text {
    Text::new().plain(kind).plain(" ").name(name)
}

pub fn plan(args: &Args) -> Result<Outcome> {
    if args.state == State::Present && args.pull == Pull::Always {
        return Err(Error::unknown(
            "`pull: always` may fetch newer images, which check mode cannot know",
        ));
    }
    let project = args.project_src.as_str();
    let ran = docker(&[
        "docker",
        "compose",
        "--project-directory",
        project,
        "config",
        "--hash",
        "*",
    ])?;
    let hashes = hashes(&text(&ran.stdout));
    let ran = docker(&[
        "docker",
        "compose",
        "--project-directory",
        project,
        "ps",
        "--all",
        "--quiet",
    ])?;
    let ids = text(&ran.stdout);
    let mut argv = vec!["docker", "inspect", "--format", INSPECT];
    argv.extend(ids.split_whitespace());
    let containers = if argv.len() > 4 {
        containers(&text(&docker(&argv)?.stdout))
    } else {
        Vec::new()
    };
    let declared = |service: &str| hashes.iter().any(|(known, _)| known == service);
    let orphans = containers
        .iter()
        .filter(|container| args.remove_orphans && !declared(&container.service));
    let mut outcome = Outcome::unchanged();
    match args.state {
        State::Present => {
            for (service, hash) in hashes.iter().filter(|(service, _)| args.wants(service)) {
                let mut found = false;
                for container in containers
                    .iter()
                    .filter(|container| &container.service == service)
                {
                    found = true;
                    if &container.hash != hash || !current_image(container)? {
                        outcome = outcome.change(
                            Effect::Update,
                            "recreate",
                            named("container", &container.name),
                        );
                    } else if !container.running {
                        outcome = outcome.change(
                            Effect::Update,
                            "start",
                            named("container", &container.name),
                        );
                    }
                }
                if !found {
                    outcome = outcome.change(Effect::Add, "create", named("service", service));
                }
            }
            for container in orphans {
                outcome = outcome.change(
                    Effect::Remove,
                    "remove",
                    named("container", &container.name),
                );
            }
        }
        State::Absent => {
            let gone = containers
                .iter()
                .filter(|container| declared(&container.service));
            for container in gone.chain(orphans) {
                outcome = outcome.change(
                    Effect::Remove,
                    "remove",
                    named("container", &container.name),
                );
            }
        }
        State::Stopped | State::Restarted => {
            let stopping = args.state == State::Stopped;
            for container in containers
                .iter()
                .filter(|container| args.wants(&container.service))
            {
                if !stopping {
                    outcome = outcome.change(
                        Effect::Update,
                        "restart",
                        named("container", &container.name),
                    );
                } else if container.running {
                    outcome =
                        outcome.change(Effect::Update, "stop", named("container", &container.name));
                }
            }
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::{containers, hashes};

    #[test]
    fn compose_and_inspect_output_are_read() {
        assert_eq!(
            hashes("ch-server 1f4a\ngrafana 286f\n"),
            vec![
                ("ch-server".to_owned(), "1f4a".to_owned()),
                ("grafana".to_owned(), "286f".to_owned())
            ]
        );
        let found = containers(
            "grafana /app-grafana-1 running 286f sha256:5dad grafana/grafana:13.0.2\nweird line\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(
            found.first().map(|container| container.name.as_str()),
            Some("app-grafana-1")
        );
        assert_eq!(found.first().map(|container| container.running), Some(true));
    }
}
