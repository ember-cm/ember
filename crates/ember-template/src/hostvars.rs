use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ember_model::{Map, Origin};
use minijinja::value::{Enumerator, Object, ObjectRepr, Value as Jinja};

use crate::shape::Probe;
use crate::{Templar, to_jinja};

pub type Hosts = BTreeMap<String, Arc<Map>>;

#[derive(Debug)]
pub(crate) struct HostVars {
    pub(crate) hosts: Arc<Hosts>,
    pub(crate) secret: Arc<AtomicBool>,
    pub(crate) probe: Arc<Probe>,
}

impl HostVars {
    fn miss(&self, message: String) {
        if let Ok(mut missed) = self.probe.missed.lock() {
            *missed = Some(message);
        }
    }
}

impl Object for HostVars {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Map
    }

    fn get_value(self: &Arc<Self>, key: &Jinja) -> Option<Jinja> {
        let name = key.as_str()?;
        if !self.hosts.contains_key(name) {
            self.miss(format!("`hostvars` has no host `{name}`"));
            return None;
        }
        Some(Jinja::from_object(HostView {
            host: name.to_owned(),
            owner: Arc::clone(self),
        }))
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::Iter(Box::new(
            self.hosts
                .keys()
                .map(|name| Jinja::from(name.as_str()))
                .collect::<Vec<_>>()
                .into_iter(),
        ))
    }
}

#[derive(Debug)]
struct HostView {
    host: String,
    owner: Arc<HostVars>,
}

impl Object for HostView {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Map
    }

    fn get_value(self: &Arc<Self>, key: &Jinja) -> Option<Jinja> {
        let name = key.as_str()?;
        let vars = self.owner.hosts.get(&self.host)?;
        let origin = Origin {
            file: Arc::from(format!("hostvars['{}']", self.host)),
            line: 0,
            column: 0,
        };
        let mut templar = Templar::shared(Arc::clone(vars));
        if self.owner.probe.running.load(Ordering::Relaxed) {
            templar = templar.running();
        }
        match templar.variable(name, &origin) {
            Ok(Some(node)) => {
                if node.tag.is_some() {
                    self.owner.secret.store(true, Ordering::Relaxed);
                }
                Some(to_jinja(&node.value))
            }
            Ok(None) => {
                self.owner.miss(format!(
                    "`hostvars['{}']` has no `{name}`; it holds the host's inventory variables only",
                    self.host
                ));
                None
            }
            Err(error) => {
                self.owner.miss(format!(
                    "`hostvars['{}'].{name}` cannot be rendered: {}",
                    self.host, error.message
                ));
                None
            }
        }
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        let names: Vec<Jinja> = self
            .owner
            .hosts
            .get(&self.host)
            .map(|vars| vars.keys().map(|name| Jinja::from(name.as_str())).collect())
            .unwrap_or_default();
        Enumerator::Iter(Box::new(names.into_iter()))
    }
}
