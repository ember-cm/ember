use ember_module::Effect;

const DRY_RUN: &str = "DRY-RUN MODE -";
const KINDS: [&str; 4] = ["Container", "Network", "Volume", "Image"];

#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: String,
    pub name: String,
    pub verb: &'static str,
    pub effect: Effect,
}

fn change(verb: &str) -> Option<(&'static str, Effect)> {
    Some(match verb {
        "Created" => ("create", Effect::Add),
        "Pulled" => ("pull", Effect::Add),
        "Built" => ("build", Effect::Add),
        "Recreated" => ("recreate", Effect::Update),
        "Started" => ("start", Effect::Update),
        "Stopped" => ("stop", Effect::Update),
        "Restarted" => ("restart", Effect::Update),
        "Killed" => ("kill", Effect::Update),
        "Removed" => ("remove", Effect::Remove),
        _ => return None,
    })
}

pub fn read(output: &str) -> Vec<Event> {
    let mut events = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let line = line.strip_prefix(DRY_RUN).unwrap_or(line).trim();
        let words: Vec<&str> = line.split_whitespace().collect();
        let (kind, name, verb) = match words.as_slice() {
            [kind, name, verb] if KINDS.contains(kind) => (kind.to_lowercase(), *name, *verb),
            [service, verb @ "Pulled"] => ("image of".to_owned(), *service, *verb),
            _ => continue,
        };
        if let Some((verb, effect)) = change(verb) {
            let event = Event {
                kind,
                name: name.to_owned(),
                verb,
                effect,
            };
            if !events.contains(&event) {
                events.push(event);
            }
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn progress_lines_become_changes() {
        let output = " Network app_default  Creating
 Network app_default  Created
 web Pulled
 Container app-db-1  Running
 Container app-web-1  Recreate
 Container app-web-1  Recreated
 Container app-web-1  Starting
 Container app-web-1  Started
DRY-RUN MODE -  Container app-old-1  Removed
";
        let shown: Vec<String> = read(output)
            .iter()
            .map(|event| format!("{} {} {}", event.verb, event.kind, event.name))
            .collect();
        assert_eq!(
            shown,
            vec![
                "create network app_default",
                "pull image of web",
                "recreate container app-web-1",
                "start container app-web-1",
                "remove container app-old-1",
            ]
        );
        assert!(read(" Container app-db-1  Running\n").is_empty());
    }
}
