//! The short output of `agent-config`: one line per change, and one count line for the files that
//! were already up to date ("Opencode config: 12 up to date"). `DOTFILES_VERBOSE=1` prints every
//! line (the `dots -v` of the pavstev/dotfiles setup sets it). Warnings always print, and each one
//! also goes to `DOTFILES_WARN_FILE` when it is set, so `dots` can count them.

use std::env;
use std::fs::OpenOptions;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// `THEME=plain` in the settings: no color codes at all. Read once per process.
fn plain_theme() -> bool {
    static PLAIN: OnceLock<bool> = OnceLock::new();
    *PLAIN.get_or_init(|| crate::setting(&crate::paths::home(), "THEME") == "plain")
}

/// Colors print when `NO_COLOR` is unset, the theme is not plain and stdout is a terminal.
fn colors_on(no_color: bool, plain: bool, tty: bool) -> bool {
    !no_color && !plain && tty
}

/// A yes/no switch that reads its source on the first call, and that a caller can set.
struct Switch(AtomicU8);

impl Switch {
    const fn new() -> Self {
        Self(AtomicU8::new(0))
    }
    /// The value; the first call stores what `read` says (0 means not read yet).
    fn get(&self, read: impl FnOnce() -> bool) -> bool {
        match self.0.load(Ordering::Relaxed) {
            0 => {
                let on = read();
                self.set(on);
                on
            }
            v => v == 2,
        }
    }
    fn set(&self, on: bool) {
        self.0.store(if on { 2 } else { 1 }, Ordering::Relaxed);
    }
}

static COLOR: Switch = Switch::new();
static VERBOSE: Switch = Switch::new();

/// True when this process prints color codes. Read once per process.
pub fn color_enabled() -> bool {
    COLOR.get(|| {
        colors_on(
            env::var_os("NO_COLOR").is_some(),
            plain_theme(),
            io::stdout().is_terminal(),
        )
    })
}

/// Turns color on or off for this process (a test does not depend on its terminal).
pub fn set_color(on: bool) {
    COLOR.set(on);
}
fn c(code: &'static str) -> &'static str {
    if color_enabled() { code } else { "" }
}
/// Sage color code for success; empty when color is off.
pub fn g() -> &'static str {
    c("\x1b[38;5;108m")
}
/// Amber color code for warnings; empty when color is off.
pub fn y() -> &'static str {
    c("\x1b[38;5;179m")
}
/// Stone color code for skipped and dim text; empty when color is off.
pub fn d() -> &'static str {
    c("\x1b[38;5;245m")
}
/// Teal color code for info; empty when color is off.
pub fn b() -> &'static str {
    c("\x1b[38;5;73m")
}
/// The reset code that ends a color; empty when color is off.
pub fn z() -> &'static str {
    c("\x1b[0m")
}

/// True when `DOTFILES_VERBOSE` is set: print every line, count nothing. The first call reads
/// the variable; `set_verbose` overrides it.
pub fn verbose() -> bool {
    VERBOSE.get(|| env::var("DOTFILES_VERBOSE").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// Turns verbose output on or off for this process.
pub fn set_verbose(on: bool) {
    VERBOSE.set(on);
}

/// The file every warning is also appended to (`DOTFILES_WARN_FILE`), read once.
fn warn_file() -> Option<&'static PathBuf> {
    static FILE: OnceLock<Option<PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| {
        env::var_os("DOTFILES_WARN_FILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    })
    .as_ref()
}

static SKIPPED: AtomicUsize = AtomicUsize::new(0);
static WRITTEN: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// While set, lines go here instead of the terminal (`capture`).
    static CAPTURED: std::cell::RefCell<Option<Vec<(String, bool)>>> = const { std::cell::RefCell::new(None) };
}

/// Print one line, on stderr when `err`. Captured lines are kept, in order.
fn emit(line: &str, err: bool) {
    let kept = CAPTURED.with(|c| match c.borrow_mut().as_mut() {
        Some(buf) => {
            buf.push((line.to_string(), err));
            true
        }
        None => false,
    });
    if kept {
        return;
    }
    if err {
        let _ = io::stdout().flush();
        eprintln!("{line}");
    } else {
        println!("{line}");
    }
}

/// Run `f` and return what it printed, one entry per line (and whether it went to
/// stderr), instead of printing it.
pub fn capture<T>(f: impl FnOnce() -> T) -> (T, Vec<(String, bool)>) {
    let outer = CAPTURED.with(|c| c.borrow_mut().replace(Vec::new()));
    let r = f();
    let lines = CAPTURED
        .with(|c| std::mem::replace(&mut *c.borrow_mut(), outer))
        .unwrap_or_default();
    (r, lines)
}

/// An info line (`»»`).
pub fn info(msg: &str) {
    emit(&format!("{}»»{} {}", b(), z(), msg), false);
}

/// A success line (`✓`).
pub fn ok(msg: &str) {
    emit(&format!("{}✓{} {}", g(), z(), msg), false);
}

/// A success line for a file that was written. It also joins the written count of `summary`.
pub fn wrote(msg: &str) {
    WRITTEN.fetch_add(1, Ordering::Relaxed);
    ok(msg);
}

/// A warning line on stderr, also appended to the warn file when there is one.
pub fn warn(msg: &str) {
    emit(&format!("{}!{}  {}", y(), z(), msg), true);
    if let Some(f) = warn_file()
        && let Ok(mut fh) = OpenOptions::new().append(true).create(true).open(f)
    {
        let _ = writeln!(fh, "{msg}");
    }
}

/// It was already there: counted toward `summary`, printed in verbose mode.
pub fn skip(msg: &str) {
    if verbose() {
        emit(
            &format!(
                "{}•{} {} {}(already set up, skipping){}",
                d(),
                z(),
                msg,
                d(),
                z()
            ),
            false,
        );
        return;
    }
    SKIPPED.fetch_add(1, Ordering::Relaxed);
}

/// The line that says what a command reads. Verbose runs only.
pub fn header(msg: &str) {
    if verbose() {
        info(msg);
    }
}

/// The count line for the files that were up to date, e.g. "Opencode config: 12 up to date, 1 written".
pub fn summary(label: &str) {
    let skipped = SKIPPED.swap(0, Ordering::Relaxed);
    let written = WRITTEN.swap(0, Ordering::Relaxed);
    if !verbose() && skipped > 0 {
        let more = if written > 0 {
            format!(", {written} written")
        } else {
            String::new()
        };
        emit(
            &format!("{}•{} {}: {} up to date{}", d(), z(), label, skipped, more),
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::colors_on;
    #[test]
    fn plain_theme_drops_color() {
        assert!(colors_on(false, false, true));
        assert!(!colors_on(false, true, true));
        assert!(!colors_on(true, false, true));
        assert!(!colors_on(false, false, false));
    }
}
