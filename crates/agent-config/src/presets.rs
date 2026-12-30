//! The opt-in presets under `plugins/ps/presets/<name>/`: which are on, their rules text, and
//! their copies in `~/.claude/rules/`.
//!
//! Everything here reads only, except `sync`, which writes only files it owns. `profile` never
//! writes, so the guard can call it on every hook run.

use crate::out::{ok, warn};
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};

/// Every preset folder, sorted.
pub const ALL: [&str; 6] = [
    "clock",
    "models",
    "no-ai-attribution",
    "plain-writing",
    "ship-to-main",
    "workflow",
];

/// The preset that a new shared install leaves off: a push to a work repo's main can hurt.
const OFF_FOR_SHARED: &str = "ship-to-main";

/// The kind of machine (AGENTS.md "Profiles"): `owner` loads the private rules, `shared` does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    Owner,
    #[default]
    Shared,
}

/// The text is neither `owner` nor `shared`.
#[derive(Debug, thiserror::Error)]
#[error("unknown profile {0:?}: use owner or shared")]
pub struct UnknownProfile(String);

impl Profile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Shared => "shared",
        }
    }
}

impl FromStr for Profile {
    type Err = UnknownProfile;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "owner" => Ok(Self::Owner),
            "shared" => Ok(Self::Shared),
            other => Err(UnknownProfile(other.to_string())),
        }
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A name that is no profile reads as `shared`.
impl From<&str> for Profile {
    fn from(s: &str) -> Self {
        s.parse().unwrap_or_default()
    }
}

impl From<&String> for Profile {
    fn from(s: &String) -> Self {
        s.as_str().into()
    }
}

impl From<&Self> for Profile {
    fn from(p: &Self) -> Self {
        *p
    }
}

/// The profile named by `DOTFILES_PROFILE`, else by the `PROFILE` setting; empty when neither is set.
pub fn named_profile(home: &Path) -> String {
    let p = std::env::var("DOTFILES_PROFILE").unwrap_or_default();
    if p.is_empty() {
        crate::setting(home, "PROFILE")
    } else {
        p
    }
}

/// The profile: the named one, else `owner` when the private rules exist, else `shared`. Read
/// only.
pub fn current_profile(home: &Path) -> Profile {
    let named = named_profile(home);
    if !named.is_empty() {
        named.as_str().into()
    } else if home.join(".config/dotfiles/owner.md").is_file() {
        Profile::Owner
    } else {
        Profile::Shared
    }
}

/// The name of `current_profile`, for callers that keep the text form.
pub fn profile(home: &Path) -> String {
    current_profile(home).to_string()
}

/// The presets that are on, in `ALL` order, and the names in the setting that no preset has.
fn parse(home: &Path, profile: Profile) -> (Vec<String>, Vec<String>) {
    let raw = crate::setting(home, "PRESETS");
    let words: Vec<&str> = raw.split([' ', ',']).filter(|w| !w.is_empty()).collect();
    let default = || -> Vec<String> {
        ALL.iter()
            .filter(|n| profile == Profile::Owner || **n != OFF_FOR_SHARED)
            .map(ToString::to_string)
            .collect()
    };
    if words.is_empty() {
        return (default(), Vec::new());
    }
    if words == ["none"] {
        return (Vec::new(), Vec::new());
    }
    if words.contains(&"all") {
        return (ALL.iter().map(ToString::to_string).collect(), Vec::new());
    }
    let want: BTreeSet<&str> = words.iter().copied().collect();
    let on = ALL
        .iter()
        .filter(|n| want.contains(**n))
        .map(ToString::to_string)
        .collect();
    let unknown = words
        .iter()
        .filter(|w| !ALL.contains(w))
        .map(ToString::to_string)
        .collect();
    (on, unknown)
}

/// The presets that are on: the `PRESETS` setting (`all`, or a list of names), else the profile
/// default (owner: every preset; shared: every preset but `ship-to-main`). A name that is no preset
/// is dropped, with one warning per run. `none` alone turns every preset off.
pub fn enabled(home: &Path, profile: impl Into<Profile>) -> Vec<String> {
    static WARNED: AtomicBool = AtomicBool::new(false);
    let (on, unknown) = parse(home, profile.into());
    if !unknown.is_empty() && !WARNED.swap(true, Ordering::Relaxed) {
        warn(&format!(
            "PRESETS names no preset called {}, so it is left out. Presets: {}",
            unknown.join(", "),
            ALL.join(" ")
        ));
    }
    on
}

/// Like `enabled`, with no warning: for the guard, which must stay quiet.
pub fn enabled_quiet(home: &Path, profile: impl Into<Profile>) -> Vec<String> {
    parse(home, profile.into()).0
}

fn dir(plugin: &Path, name: &str) -> PathBuf {
    plugin.join("presets").join(name)
}

/// The rules of the named presets without their front matter, one blank line apart. A preset with
/// no `rules.md` adds nothing.
pub fn rules_text(plugin: &Path, names: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for n in names {
        let Ok(text) = fs::read_to_string(dir(plugin, n).join("rules.md")) else {
            continue;
        };
        let (_, body) = crate::split_frontmatter(&text);
        let body = body.trim();
        if !body.is_empty() {
            parts.push(body.to_string());
        }
    }
    parts.join("\n\n")
}

/// The first line of every rules file `sync` writes. A file without it is never touched.
pub const SYNC_MARK: &str =
    "<!-- generated-by: ps-harness (ps plugin). Change the plugin settings, not this file. -->";
/// The mark from the time this repo was called agent-kit. A file with it counts as synced too.
const OLD_SYNC_MARK: &str =
    "<!-- generated-by: agent-kit (ps plugin). Change the plugin settings, not this file. -->";

/// A rules file `sync` wrote: a plain file whose first line is the mark.
fn synced(path: &Path) -> bool {
    !crate::is_symlink(path)
        && fs::read_to_string(path).is_ok_and(
            |t| matches!(t.lines().next(), Some(l) if l == SYNC_MARK || l == OLD_SYNC_MARK),
        )
}

/// Write `text` to `dst` with the mark on top, unless it already matches. Honors the dry run.
/// Returns true when the file is (or would be) written.
fn write_synced(dst: &Path, body: &str) -> bool {
    let text = format!("{SYNC_MARK}\n{}\n", body.trim());
    if fs::read_to_string(dst).is_ok_and(|old| old == text) {
        return false;
    }
    if !crate::dry() {
        let tmp = dst.with_extension("md.tmp");
        if fs::write(&tmp, &text).is_err() || fs::rename(&tmp, dst).is_err() {
            warn(&format!("could not write {}", crate::tilde(dst)));
            return false;
        }
    }
    ok(&format!("wrote {}", crate::tilde(dst)));
    true
}

fn remove_synced(path: &Path, what: &str) {
    if synced(path) && (crate::dry() || fs::remove_file(path).is_ok()) {
        ok(&format!("removed the {what} copy"));
    }
}

/// Copy the core rules and the rules of each named preset from the plugin into
/// `~/.claude/rules/` (`ps-core.md`, `preset-<name>.md`), each with `SYNC_MARK` on top, and remove
/// the copies of presets that are off. A file there without the mark (a link, your own file) wins
/// and is left alone, so a rule never loads twice. Returns how many files it wrote.
pub fn sync(plugin: &Path, home: &Path, names: &[String]) -> usize {
    let rules = home.join(".claude").join("rules");
    if !crate::dry() && fs::create_dir_all(&rules).is_err() {
        warn(&format!("could not make {}", crate::tilde(&rules)));
        return 0;
    }
    let mut wrote = 0;
    let core = rules.join("ps-core.md");
    if let Ok(text) = fs::read_to_string(plugin.join("core").join("rules.md"))
        && (!crate::sys::os::exists_or_link(&core) || synced(&core))
    {
        wrote += usize::from(write_synced(&core, &text));
    }
    for n in names {
        let Ok(text) = fs::read_to_string(dir(plugin, n).join("rules.md")) else {
            continue;
        };
        let dst = rules.join(format!("preset-{n}.md"));
        if crate::sys::os::exists_or_link(&dst) && !synced(&dst) {
            continue; // a dotfiles link or the user's own file
        }
        let (_, body) = crate::split_frontmatter(&text);
        wrote += usize::from(write_synced(&dst, &body));
    }
    let Ok(entries) = fs::read_dir(&rules) else {
        return wrote;
    };
    for e in entries.filter_map(Result::ok) {
        let file = e.file_name().to_string_lossy().into_owned();
        if let Some(name) = file
            .strip_prefix("preset-")
            .and_then(|r| r.strip_suffix(".md"))
            && !names.iter().any(|n| n == name)
        {
            remove_synced(&e.path(), &format!("{name} preset"));
        }
    }
    wrote
}
