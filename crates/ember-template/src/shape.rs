use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ember_model::Shape;
use minijinja::value::{Enumerator, Object, ObjectRepr, Value as Jinja};

#[derive(Debug, Default)]
pub(crate) struct Probe {
    pub(crate) touched: AtomicBool,
    pub(crate) running: AtomicBool,
    pub(crate) missed: Mutex<Option<String>>,
    pub(crate) roots: Mutex<HashSet<String>>,
}

impl Probe {
    fn touch(&self, path: &str) {
        self.touched.store(true, Ordering::Relaxed);
        let root = path.split(['.', '[']).next().unwrap_or(path);
        if let Ok(mut roots) = self.roots.lock()
            && !roots.contains(root)
        {
            roots.insert(root.to_owned());
        }
    }

    pub(crate) fn miss(&self, message: String) {
        if let Ok(mut missed) = self.missed.lock() {
            *missed = Some(message);
        }
    }

    pub(crate) fn take_missed(&self) -> Option<String> {
        self.missed.lock().ok().and_then(|mut missed| missed.take())
    }
}

#[derive(Debug)]
pub(crate) struct Placeholder {
    shape: Shape,
    path: String,
    probe: Arc<Probe>,
}

impl Placeholder {
    pub(crate) fn value(shape: Shape, path: String, probe: &Arc<Probe>) -> Jinja {
        Jinja::from_object(Self {
            shape,
            path,
            probe: Arc::clone(probe),
        })
    }

    fn child(&self, shape: &Shape, path: String) -> Jinja {
        Self::value(shape.clone(), path, &self.probe)
    }
}

impl Object for Placeholder {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        match self.shape {
            Shape::Unknown => ObjectRepr::Plain,
            Shape::List(_) => ObjectRepr::Seq,
            Shape::Map(_) => ObjectRepr::Map,
        }
    }

    fn get_value(self: &Arc<Self>, key: &Jinja) -> Option<Jinja> {
        self.probe.touch(&self.path);
        match &self.shape {
            Shape::Unknown => Some(self.child(&Shape::Unknown, format!("{}.{key}", self.path))),
            Shape::List(item) => Some(self.child(item, format!("{}[{key}]", self.path))),
            Shape::Map(fields) => {
                let name = key.as_str()?;
                if let Some((_, shape)) = fields.iter().find(|(field, _)| field == name) {
                    return Some(self.child(shape, format!("{}.{name}", self.path)));
                }
                if let Ok(mut missed) = self.probe.missed.lock() {
                    let known: Vec<&str> = fields.iter().map(|(field, _)| field.as_str()).collect();
                    *missed = Some(format!(
                        "`{}` has no `{name}`; it has {}",
                        self.path,
                        known.join(", ")
                    ));
                }
                None
            }
        }
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        self.probe.touch(&self.path);
        match &self.shape {
            Shape::Unknown => Enumerator::NonEnumerable,
            Shape::List(item) => Enumerator::Iter(Box::new(std::iter::once(
                self.child(item, format!("{}[0]", self.path)),
            ))),
            Shape::Map(fields) => Enumerator::Iter(Box::new(
                fields
                    .iter()
                    .map(|(name, _)| Jinja::from(name.as_str()))
                    .collect::<Vec<_>>()
                    .into_iter(),
            )),
        }
    }

    fn is_true(self: &Arc<Self>) -> bool {
        self.probe.touch(&self.path);
        true
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.probe.touch(&self.path);
        write!(f, "<{} at run time>", self.path)
    }
}
