use std::io::{IsTerminal, Write};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const TITLE_WIDTH: usize = 60;
const TICK: Duration = Duration::from_millis(100);
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const SPINNER_ASCII: [&str; 4] = ["|", "/", "-", "\\"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Color {
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Ok,
    Changed,
    Failed,
    Unknown,
    Dim,
    Bold,
    Role,
    Error,
    Frame,
    Name,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbol {
    Ok,
    Changed,
    Failed,
    Unknown,
    Info,
    Quiet,
    Role,
    Top,
    Bar,
    Bottom,
    More,
    To,
}

struct Live {
    title: String,
    count: usize,
    total: usize,
    started: Instant,
    frame: usize,
}

struct Console {
    color: bool,
    unicode: bool,
    verbosity: u8,
    live: Option<Mutex<Option<Live>>>,
}

static CONSOLE: OnceLock<Console> = OnceLock::new();

pub fn init(color: Color, verbosity: u8) {
    let terminal = std::io::stdout().is_terminal();
    let color = match color {
        Color::Always => true,
        Color::Never => false,
        Color::Auto => {
            terminal && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        }
    };
    let console = Console {
        color,
        unicode: utf8_locale(),
        verbosity,
        live: terminal.then(|| Mutex::new(None)),
    };
    if CONSOLE.set(console).is_ok() && terminal {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(TICK);
                let console = get();
                if let Some(live) = &console.live
                    && let Ok(mut live) = live.lock()
                    && let Some(state) = live.as_mut()
                {
                    state.frame = state.frame.wrapping_add(1);
                    let mut out = std::io::stdout().lock();
                    draw(console, &mut out, state);
                }
            }
        });
    }
}

fn get() -> &'static Console {
    CONSOLE.get_or_init(|| Console {
        color: false,
        unicode: utf8_locale(),
        verbosity: 0,
        live: None,
    })
}

fn utf8_locale() -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            value.contains("utf-8") || value.contains("utf8")
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub color: bool,
    pub unicode: bool,
}

impl Style {
    pub fn paint(self, paint: Paint, text: &str) -> String {
        if !self.color || text.is_empty() {
            return text.to_owned();
        }
        let code = match paint {
            Paint::Ok => "32",
            Paint::Changed => "33",
            Paint::Failed => "31",
            Paint::Unknown => "36",
            Paint::Dim => "2",
            Paint::Bold => "1",
            Paint::Role => "34",
            Paint::Error => "1;31",
            Paint::Frame => "1;34",
            Paint::Name => "36",
        };
        format!("\x1b[{code}m{text}\x1b[0m")
    }

    pub fn symbol(self, symbol: Symbol) -> &'static str {
        match (symbol, self.unicode) {
            (Symbol::Ok, true) => "✓",
            (Symbol::Ok, false) => "v",
            (Symbol::Changed, _) => "~",
            (Symbol::Failed, true) => "✗",
            (Symbol::Failed, false) => "x",
            (Symbol::Unknown, _) => "?",
            (Symbol::Info, true) => "•",
            (Symbol::Info, false) => "*",
            (Symbol::Quiet, true) => "·",
            (Symbol::Quiet, false) => "-",
            (Symbol::Role, true) => "›",
            (Symbol::Role, false) => ">",
            (Symbol::Top, true) => "╭─",
            (Symbol::Top, false) => ",-",
            (Symbol::Bar, true) => "│",
            (Symbol::Bar, false) => "|",
            (Symbol::Bottom, true) => "╰─",
            (Symbol::Bottom, false) => "`-",
            (Symbol::More, true) => "…",
            (Symbol::More, false) => "...",
            (Symbol::To, true) => "→",
            (Symbol::To, false) => "->",
        }
    }
}

pub fn style() -> Style {
    let console = get();
    Style {
        color: console.color,
        unicode: console.unicode,
    }
}

pub fn verbosity() -> u8 {
    get().verbosity
}

pub fn seconds(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs_f64();
    if seconds < 10.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{seconds:.0} s")
    }
}

pub fn say(line: &str) {
    let console = get();
    let mut out = std::io::stdout().lock();
    match &console.live {
        Some(live) => {
            let mut live = live
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = write!(out, "\r\x1b[2K");
            let _ = writeln!(out, "{line}");
            if let Some(state) = live.as_mut() {
                draw(console, &mut out, state);
            }
        }
        None => {
            let _ = writeln!(out, "{line}");
        }
    }
}

pub fn progress(title: &str, count: usize, total: usize) {
    let console = get();
    let Some(live) = &console.live else {
        return;
    };
    let mut live = live
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let frame = live.as_ref().map_or(0, |old| old.frame);
    let state = live.insert(Live {
        title: title.to_owned(),
        count,
        total,
        started: Instant::now(),
        frame,
    });
    let mut out = std::io::stdout().lock();
    draw(console, &mut out, state);
}

pub fn idle() {
    let Some(live) = &get().live else {
        return;
    };
    let mut live = live
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if live.take().is_some() {
        let mut out = std::io::stdout().lock();
        let _ = write!(out, "\r\x1b[2K");
        let _ = out.flush();
    }
}

fn draw(console: &Console, out: &mut impl Write, state: &Live) {
    let frames: &[&str] = if console.unicode {
        &SPINNER
    } else {
        &SPINNER_ASCII
    };
    let frame = frames
        .get(state.frame % frames.len())
        .copied()
        .unwrap_or_default();
    let elapsed = state.started.elapsed();
    let mut counter = format!("{}/{}", state.count, state.total);
    if elapsed >= Duration::from_secs(1) {
        counter.push_str(&format!("  {}", seconds(elapsed)));
    }
    let room = columns()
        .map_or(TITLE_WIDTH, |columns| {
            columns.saturating_sub(counter.chars().count() + 5)
        })
        .min(TITLE_WIDTH);
    let _ = write!(
        out,
        "\r\x1b[2K{frame} {}  {}",
        shorten(&state.title, room),
        style().paint(Paint::Dim, &counter)
    );
    let _ = out.flush();
}

fn columns() -> Option<usize> {
    rustix::termios::tcgetwinsize(std::io::stdout())
        .ok()
        .map(|size| usize::from(size.ws_col))
        .filter(|columns| *columns > 0)
}

fn shorten(title: &str, room: usize) -> String {
    if title.chars().count() <= room {
        return title.to_owned();
    }
    let more = style().symbol(Symbol::More);
    let mut shown: String = title
        .chars()
        .take(room.saturating_sub(more.chars().count()))
        .collect();
    shown.push_str(more);
    shown
}

pub fn tell(message: &str) {
    idle();
    let _ = writeln!(std::io::stderr(), "{message}");
}

pub fn line(prompt: &str) -> Option<String> {
    idle();
    from_terminal(prompt, false)
}

pub fn hidden(prompt: &str) -> Option<String> {
    idle();
    from_terminal(prompt, true)
}

pub fn value(prompt: &str) -> Result<String, String> {
    if std::io::stdin().is_terminal() {
        return hidden(prompt).ok_or_else(|| "cannot read from the terminal".to_owned());
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
        .map_err(|error| format!("cannot read stdin: {error}"))?;
    Ok(text.strip_suffix('\n').map(str::to_owned).unwrap_or(text))
}

fn from_terminal(prompt: &str, hide: bool) -> Option<String> {
    use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    let before = tcgetattr(&tty).ok()?;
    if hide {
        let mut quiet = before.clone();
        quiet.local_modes.remove(LocalModes::ECHO);
        tcsetattr(&tty, OptionalActions::Flush, &quiet).ok()?;
    }
    let _ = (&tty).write_all(prompt.as_bytes());
    let mut answer = String::new();
    let read = std::io::BufRead::read_line(&mut std::io::BufReader::new(&tty), &mut answer);
    if hide {
        let _ = tcsetattr(&tty, OptionalActions::Flush, &before);
        let _ = (&tty).write_all(b"\n");
    }
    read.ok()?;
    Some(answer.trim_end_matches(['\r', '\n']).to_owned())
}

pub fn ask(question: &str) -> bool {
    matches!(reply(&format!("{question} [y/N]")).as_str(), "y" | "yes")
}

pub fn reply(question: &str) -> String {
    idle();
    {
        let mut out = std::io::stdout().lock();
        let _ = write!(out, "{question} ");
        let _ = out.flush();
    }
    let mut answer = String::new();
    let read = std::io::stdin().read_line(&mut answer);
    if !std::io::stdin().is_terminal() {
        say(answer.trim());
    }
    match read {
        Ok(0) | Err(_) => String::new(),
        Ok(_) => answer.trim().to_ascii_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::shorten;

    #[test]
    fn titles_are_cut_to_the_room_left() {
        assert_eq!(shorten("short", 10), "short");
        let cut = shorten("system › Source the ops shell profile", 12);
        assert!(cut.chars().count() <= 12, "{cut}");
        assert!(cut.starts_with("system › S"), "{cut}");
    }
}
