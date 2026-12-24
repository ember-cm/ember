use super::{Canvas, draw};
use crate::console::{self, Paint, Symbol};
use crate::packages::{Moved, Pin};

pub fn pins(pins: &[Pin]) {
    draw(|canvas| {
        for pin in pins {
            lines(canvas, pin);
        }
    });
}

pub fn write_lock(lock: &str) -> bool {
    console::ask(&format!("\nwrite {lock}?"))
}

fn lines(canvas: &mut Canvas, pin: &Pin) {
    let to = canvas.symbol(Symbol::To);
    let namespace = &pin.namespace;
    canvas.line(match &pin.moved {
        Moved::New(remote) => format!("{namespace}: new, {remote}"),
        Moved::Republished(remote) => format!(
            "{namespace}: {} its files differ from the pinned ones, though {remote} is the same version",
            canvas.paint(Paint::Changed, "republished:")
        ),
        Moved::Version { source, from, to: version } => {
            format!("{namespace}: {from} {to} {version} ({source})")
        }
        Moved::Source { from, to: remote } => format!("{namespace}: {from} {to} {remote}"),
        Moved::Dropped(remote) => {
            format!("{namespace}: {remote} is no longer in ember.yml, so its pin goes")
        }
    });
    if matches!(pin.moved, Moved::Dropped(_)) {
        return;
    }
    if pin.uncached {
        canvas.line("  the pinned version is not cached, so every capability is listed");
    }
    for (module, grant) in &pin.added {
        let plus = canvas.paint(Paint::Ok, "+");
        canvas.line(format!("  {plus} {namespace}.{module} may {grant}"));
    }
    for (module, grant) in &pin.removed {
        let minus = canvas.paint(Paint::Failed, "-");
        canvas.line(format!(
            "  {minus} {namespace}.{module} may no longer {grant}"
        ));
    }
    if pin.added.is_empty() && pin.removed.is_empty() {
        canvas.line("  capabilities unchanged");
    }
}
