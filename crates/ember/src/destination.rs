use ember_inventory::Inventory;
use ember_model::{Error, Node, Tag, Value};
use ember_template::Templar;

use crate::builtins;
use crate::connection::{Become, Destination, Via};

pub const NAME: &str = "connection";
const SETTINGS: &str = "the settings are host, user, port, ssh_options, become and type";

pub fn for_host(inventory: &Inventory, host: &str) -> Result<Destination, String> {
    let mut scope = crate::scope::inventory_vars(inventory, host)?;
    scope.extend(builtins::for_host(inventory, host, None));
    resolve(host, &scope)
}

pub fn resolve(host: &str, scope: &ember_model::Map) -> Result<Destination, String> {
    let Some(node) = scope.get(NAME).cloned() else {
        return Ok(Destination {
            name: host.to_owned(),
            host: host.to_owned(),
            ..Destination::default()
        });
    };
    let templar = Templar::new(scope);
    let rendered = templar
        .render(&node)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("{}: `{NAME}` is omitted", node.origin))?;
    parse(host, &rendered).map_err(|error| error.to_string())
}

pub fn parse(host: &str, node: &Node) -> Result<Destination, Error> {
    let Value::Map(entries) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{NAME}` must be a map of settings"),
        )
        .hint(SETTINGS));
    };
    let mut destination = Destination {
        name: host.to_owned(),
        host: host.to_owned(),
        ..Destination::default()
    };
    let mut given = Vec::new();
    for (key, value) in entries {
        let path = format!("{NAME}.{key}");
        if key != "type" {
            given.push((key.as_str(), path.clone(), value.origin.clone()));
        }
        match key.as_str() {
            "host" => {
                destination.host = text(value, &path)?;
                if destination.host.is_empty() {
                    return Err(Error::new(
                        value.origin.clone(),
                        format!("`{path}` is empty"),
                    ));
                }
            }
            "user" => destination.user = Some(text(value, &path)?),
            "port" => destination.port = Some(port(value, &path)?),
            "become" => {
                destination.switch = match text(value, &path)?.as_str() {
                    "sudo" => Become::Sudo,
                    "doas" => Become::Doas,
                    "su" => Become::Su,
                    other => {
                        return Err(Error::new(
                            value.origin.clone(),
                            format!("`{other}` is not a way to become another user"),
                        )
                        .hint("`connection.become` is sudo, doas or su"));
                    }
                };
            }
            "ssh_options" => {
                let Value::List(items) = &value.value else {
                    return Err(Error::new(
                        value.origin.clone(),
                        format!("`{path}` must be a list of ssh arguments"),
                    )
                    .hint("write it as a list, such as [-o, ProxyJump=bastion]"));
                };
                for item in items {
                    destination.options.push(text(item, &path)?);
                }
            }
            "type" => {
                destination.via = match text(value, &path)?.as_str() {
                    "ssh" => Via::Ssh,
                    "local" => Via::Local,
                    "docker" => Via::Docker,
                    "podman" => Via::Podman,
                    other => {
                        return Err(Error::new(
                            value.origin.clone(),
                            format!("connection type `{other}` is not supported"),
                        )
                        .hint("the connection types are ssh, local, docker and podman"));
                    }
                };
            }
            other => {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("unknown connection setting `{other}`"),
                )
                .hint(SETTINGS));
            }
        }
    }
    let (kept, hint): (&[&str], &str) = match destination.via {
        Via::Ssh => return Ok(destination),
        Via::Local => (
            &["become"],
            "a local connection runs on this machine as the current user",
        ),
        Via::Docker | Via::Podman => (
            &["host", "user", "become"],
            "a container connection takes `host`, the container's name, and `user`",
        ),
    };
    if let Some((_, path, origin)) = given.into_iter().find(|(key, _, _)| !kept.contains(key)) {
        let kind = match destination.via {
            Via::Docker => "docker",
            Via::Podman => "podman",
            _ => "local",
        };
        return Err(Error::new(
            origin,
            format!("`{path}` has no effect with connection type {kind}"),
        )
        .hint(hint));
    }
    if destination.host.starts_with('-') {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{}` is not a container name", destination.host),
        ));
    }
    Ok(destination)
}

fn secret_check(node: &Node, path: &str) -> Result<(), Error> {
    if matches!(
        node.tag,
        Some(Tag::Secret | Tag::Encrypted | Tag::Decrypted)
    ) {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}` cannot be a secret"),
        )
        .hint("connection settings become ssh arguments, which other users can see in the process list"));
    }
    Ok(())
}

fn text(node: &Node, path: &str) -> Result<String, Error> {
    secret_check(node, path)?;
    match &node.value {
        Value::Str(text) => Ok(text.clone()),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be text"),
        )),
    }
}

fn port(node: &Node, path: &str) -> Result<u16, Error> {
    secret_check(node, path)?;
    match &node.value {
        Value::Int(number) => u16::try_from(*number)
            .ok()
            .filter(|port| *port > 0)
            .ok_or_else(|| {
                Error::new(
                    node.origin.clone(),
                    format!("`{path}` must be a port from 1 to 65535, not {number}"),
                )
            }),
        Value::Str(text) if text.parse::<u16>().is_ok() => Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be a number, not text"),
        )
        .hint(format!("write {text} without quotes"))),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be a port from 1 to 65535"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    use ember_model::Tag;

    fn node(source: &str) -> ember_model::Node {
        ember_yaml::load(source, "host_vars/web.yml").unwrap()
    }

    #[test]
    fn reads_every_setting() {
        let destination = parse(
            "web",
            &node("{host: 10.0.0.5, user: deploy, port: 2222, ssh_options: [-o, ProxyJump=bastion], type: ssh}"),
        )
        .unwrap();
        assert_eq!(destination.host, "10.0.0.5");
        assert_eq!(destination.user.as_deref(), Some("deploy"));
        assert_eq!(destination.port, Some(2222));
        assert_eq!(destination.options, ["-o", "ProxyJump=bastion"]);
        assert_eq!(parse("web", &node("{}")).unwrap().host, "web");
        assert_eq!(
            parse("web", &node("{type: local}")).unwrap().via,
            super::Via::Local
        );
        let container = parse("web", &node("{type: podman, host: web-1, user: app}")).unwrap();
        assert_eq!(container.via, super::Via::Podman);
        assert_eq!(container.host, "web-1");
        assert_eq!(
            parse("web", &node("{become: doas}")).unwrap().switch,
            super::Become::Doas
        );
        assert!(
            parse("web", &node("{become: pbrun}"))
                .unwrap_err()
                .to_string()
                .contains("sudo, doas or su")
        );
    }

    #[test]
    fn wrong_settings_point_at_the_value() {
        let error = |source: &str| parse("web", &node(source)).unwrap_err().to_string();
        let message = error("{hots: x}");
        assert!(
            message.contains("unknown connection setting `hots`"),
            "{message}"
        );
        assert!(message.contains("host_vars/web.yml:1:8"), "{message}");
        let message = error("{port: '22'}");
        assert!(message.contains("write 22 without quotes"), "{message}");
        assert!(error("{port: 70000}").contains("from 1 to 65535, not 70000"));
        assert!(error("{port: 0}").contains("from 1 to 65535"));
        assert!(error("{ssh_options: -v}").contains("must be a list"));
        assert!(error("{ssh_options: [1]}").contains("must be text"));
        assert!(error("{type: lxc}").contains("`lxc` is not supported"));
        assert!(
            error("{type: docker, port: 22}")
                .contains("`connection.port` has no effect with connection type docker")
        );
        assert!(error("{type: local, user: x}").contains("`connection.user` has no effect"));
        assert!(error("{host: ''}").contains("is empty"));
        assert!(error("[a]").contains("must be a map"));
    }

    #[test]
    fn secrets_are_refused() {
        let mut settings = node("{user: deploy}");
        if let ember_model::Value::Map(entries) = &mut settings.value {
            entries.get_mut("user").unwrap().tag = Some(Tag::Secret);
        }
        let message = parse("web", &settings).unwrap_err().to_string();
        assert!(message.contains("cannot be a secret"), "{message}");
    }
}
