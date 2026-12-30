//! The `agent-config` library: builds the config that Cursor and Opencode read from the ps plugin
//! (`plugins/ps`), and copies the plugin rules into `~/.claude/rules`. It also holds the modules
//! behind the guard, status line and skill binaries. Hooks and skills reach them through
//! `rust-bin`.
use clap::{Parser, Subcommand};
use presets::Profile;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The marker of a file this crate wrote. A file without it is the user's and is never touched.
const MARK: &str = "generated-by: ps-harness";
/// The markers that older files carry: from before the split from dotfiles, and from the time
/// this repo was called agent-kit. They count as ours too.
const OLD_MARK: &str = "generated-by: dotfiles";
const KIT_MARK: &str = "generated-by: agent-kit";
// The paths below live in the `dots settings` folder (the pavstev/dotfiles setup). They stay so
// the owner's settings, private rules and on-disk state keep working; a missing file is fine.
const OWNER_MD: &str = ".config/dotfiles/owner.md";
const SETTINGS: &str = ".config/dotfiles/settings";
const MANAGED: &str = ".dotfiles-managed.json";
const USER_RULES_MARK: &str = ".config/dotfiles/cursor-user-rules.sha256";
/// The settings Claude Code runs with.
const LIVE_REL: &str = ".claude/settings.json";
/// The launcher in the plugin data folder: its path stays the same across plugin versions.
pub const LAUNCHER: &str = "~/.claude/plugins/data/ps-harness/bin/rust-bin";
/// The Cursor CLI status line command: the `statusline` bin through `LAUNCHER`.
const STATUSLINE_CMD: &str = "sh ~/.claude/plugins/data/ps-harness/bin/rust-bin statusline";

/// True when the text carries our marker (new or old).
fn has_mark(text: &str) -> bool {
    text.contains(MARK) || text.contains(OLD_MARK) || text.contains(KIT_MARK)
}
/// The note placed above the rules in Cursor: how Claude's tool and agent names map to Cursor's.
pub const CURSOR_NOTE: &str = "> In Cursor, read \"Claude\" as \"the agent\". Claude Code tool names map to Cursor:\n> Agent = Task (subagent), AskUserQuestion = AskQuestion, `/ps:*` skills work the same.\n> Rules about Claude-only features apply where Cursor has an equivalent.\n> Task accepts only these subagent_type values: generalPurpose, explore, cursor-guide,\n> ci-investigator, bugbot, security-review, best-of-n-runner. A named agent from the agents\n> table (code-reviewer, task-implementer, ...) is not one of them. Spawn generalPurpose and put\n> this in the prompt: \"Read ~/.cursor/agents/<name>.md first and follow it.\" Plain lookups use explore.\n\n";
const OPENCODE_NOTE: &str = "> In OpenCode, read \"Claude\" as \"the agent\". Claude Code tool names map to OpenCode:\n> Agent = Task (subagent), AskUserQuestion = `question`, `/ps:*` skills work the same.\n> Rules about Claude-only features apply where OpenCode has an equivalent.\n\n";
const WRITE_TOOLS: [&str; 5] = ["Write", "Edit", "MultiEdit", "NotebookEdit", "Bash"];

static DRY: AtomicBool = AtomicBool::new(false);
/// True when this run is a dry run: writers report what they would do and change nothing.
pub fn dry() -> bool {
    DRY.load(Ordering::Relaxed)
}
/// Turns the dry run on or off for the whole process.
pub fn set_dry(v: bool) {
    DRY.store(v, Ordering::Relaxed);
}

/// Why a part of a command could not do its job. The command reports it as `skipped a part`.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// A permission list in `cli-config.json` is not an array.
    #[error("permissions.{0} in cli-config.json is not a list")]
    NotAList(&'static str),
    /// A part of `cli-config.json` that agent-config edits is not an object.
    #[error("{0} is not a JSON object")]
    NotAnObject(&'static str),
}

/// A Claude permission rule: `Tool(arg)`.
static RULE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\w+)\((.*)\)$").expect("RULE_RE is a valid literal regex"));
/// The wildcard end of a Bash rule: `:*` or ` *`.
static WILDCARD_END_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(:\*|\s\*)$").expect("WILDCARD_END_RE is a valid literal regex"));
/// The front matter block of a Markdown file.
static FRONTMATTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)^---\n(.*?)\n---\n?(.*)$").expect("FRONTMATTER_RE is a valid literal regex")
});
/// A `key: value` line of front matter.
static KEY_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z0-9_-]+):(?:\s+(.*)|\s*)$").expect("KEY_LINE_RE is a valid literal regex")
});
/// A `- item` line of front matter.
static ITEM_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*-\s+(.*)$").expect("ITEM_LINE_RE is a valid literal regex"));

pub mod codeview;
pub mod gitutil;
pub mod guard_checks;
pub mod leftovers;
pub mod out;
pub mod paths;
pub mod port;
pub mod presets;
pub mod proj;
pub mod pycompat;
pub mod quiet_out;
pub mod redact;
pub mod scan;
pub mod stores;
pub mod sys;
pub mod transcript;
pub use out::{color_enabled, header, info, ok, skip, summary, verbose, warn, wrote};

/// The path with the home folder shown as `~`, for messages.
pub fn tilde(p: &Path) -> String {
    let home = paths::home();
    let s = p.display().to_string();
    let h = home.display().to_string();
    if s == h {
        return "~".to_string();
    }
    if s.starts_with(&format!("{h}/")) {
        return format!("~{}", &s[h.len()..]);
    }
    s
}

/// The harness checkout named by `PS_HARNESS_DIR` (tests and development).
fn repo_override() -> Option<PathBuf> {
    env::var("PS_HARNESS_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The harness checkout: `PS_HARNESS_DIR`, else the nearest folder at or above the working folder
/// that holds the ps plugin (`plugins/ps/.claude-plugin/plugin.json`).
fn find_repo() -> Option<PathBuf> {
    if let Some(r) = repo_override() {
        return Some(r);
    }
    let mut cur = env::current_dir().ok()?;
    loop {
        if is_plugin_dir(&cur.join("plugins").join("ps")) {
            return Some(cur);
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// True when `dir` is a ps plugin folder (it holds `.claude-plugin/plugin.json`).
fn is_plugin_dir(dir: &Path) -> bool {
    dir.join(".claude-plugin").join("plugin.json").is_file()
}

/// The ps plugin folder, the source of all generated config. First match wins: `PS_HARNESS_DIR`,
/// then `CLAUDE_PLUGIN_ROOT` (set for plugin hooks), then a checkout around the working folder,
/// then `PLUGIN_ROOT` in the plugin data `config` file (which `ensure` writes, for the status line
/// and skill calls).
pub fn claude_dir() -> PathBuf {
    if let Some(r) = repo_override() {
        return r.join("plugins").join("ps");
    }
    if let Ok(v) = env::var("CLAUDE_PLUGIN_ROOT")
        && !v.is_empty()
        && is_plugin_dir(Path::new(&v))
    {
        return PathBuf::from(v);
    }
    if let Some(r) = find_repo() {
        return r.join("plugins").join("ps");
    }
    let saved = config_value(
        &plugin_data_dir(&paths::home()).join("config"),
        "PLUGIN_ROOT",
    );
    if !saved.is_empty() && is_plugin_dir(Path::new(&saved)) {
        return PathBuf::from(saved);
    }
    PathBuf::from(".").join("plugins").join("ps")
}

/// The ps plugin data folder: `CLAUDE_PLUGIN_DATA`, else `~/.claude/plugins/data/ps-harness`.
pub fn plugin_data_dir(home: &Path) -> PathBuf {
    match env::var("CLAUDE_PLUGIN_DATA") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => home
            .join(".claude")
            .join("plugins")
            .join("data")
            .join("ps-harness"),
    }
}
/// The `cursor/` folder of the plugin (Cursor-only sources such as `mcp.json`).
pub fn cursor_src_dir() -> PathBuf {
    claude_dir().join("cursor")
}
/// The launcher that Cursor's and Opencode's hooks run: `rust-bin --hook guard_cursor <mode>`.
/// For an installed plugin it is the copy in the plugin data folder, whose path stays the same
/// across plugin versions; in a checkout it is the checkout's own.
pub fn guard_path() -> PathBuf {
    let data = plugin_data_dir(&paths::home()).join("bin").join("rust-bin");
    if find_repo().is_none() && data.is_file() {
        return data;
    }
    claude_dir().join("bin").join("rust-bin")
}

/// The plugin folder by a path that stays the same across plugin versions, for links from other
/// tools: `<plugin data>/plugin` (a link `ensure` keeps on the current version) for an installed
/// plugin, else `claude_dir()`.
pub fn stable_plugin_dir() -> PathBuf {
    let data = plugin_data_dir(&paths::home()).join("plugin");
    if find_repo().is_none() && is_plugin_dir(&data) {
        return data;
    }
    claude_dir()
}

/// True for a link into the plugin's skills `src`, or into the data folder the plugin had under its
/// old name (`ps-agent-kit`): those move over.
fn is_our_skill_link(p: &Path, src: &Path) -> bool {
    let old = Path::new("plugins/data/ps-agent-kit/plugin/skills");
    is_symlink(p)
        && fs::read_link(p).is_ok_and(|t| {
            t.starts_with(src) || t.parent().is_some_and(|folder| folder.ends_with(old))
        })
}

/// Link each skill folder of the plugin into `dest/<name>` (Cursor and Opencode read skills
/// there), and remove our links to skills that are gone. A file or folder there that is not a
/// link into the plugin's skills stays as it is.
pub fn link_skills(dest: &Path) {
    let src = stable_plugin_dir().join("skills");
    let Ok(entries) = fs::read_dir(&src) else {
        return; // no skills, nothing to link
    };
    let mut names = Vec::new();
    for e in entries.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().into_owned();
        if !e.path().join("SKILL.md").is_file() {
            continue;
        }
        let dst = dest.join(&name);
        if sys::os::exists_or_link(&dst) && !is_our_skill_link(&dst, &src) {
            warn(&format!(
                "{} is not a link of ours, left untouched",
                tilde(&dst)
            ));
            continue;
        }
        sys::link::link_item(&e.path(), &dst);
        names.push(name);
    }
    let Ok(entries) = fs::read_dir(dest) else {
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        if names.contains(&name) {
            continue;
        }
        if is_our_skill_link(&p, &src) && fs::remove_file(&p).is_ok() {
            ok(&format!("removed the {name} skill link"));
        }
    }
}

/// The "what is left" file of a session: `<cache dir>/dots/status/<session>.txt`, one line
/// `<n>\t<first open step>`. The guard's Stop pass writes it; the statusline reads it. Only
/// `[A-Za-z0-9_-]` of the session id is kept, so the id cannot leave the folder.
pub fn status_path(session: &str) -> PathBuf {
    let mut name: String = session
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect();
    if name.is_empty() {
        name.push('_');
    }
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from(".cache"))
        .join("dots")
        .join("status")
        .join(format!("{name}.txt"))
}

/// The file as text, or `None` when it cannot be read.
pub fn read_text(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok()
}

/// True when the path itself is a symlink (a link to a missing target counts).
pub fn is_symlink(p: &Path) -> bool {
    p.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

/// The value without one pair of matching quotes, with JSON escapes read for double quotes.
pub fn unquote(v: &str) -> String {
    let bytes = v.as_bytes();
    if v.len() >= 2 && bytes[0] == bytes[v.len() - 1] && (bytes[0] == b'"' || bytes[0] == b'\'') {
        if bytes[0] == b'"'
            && let Ok(s) = serde_json::from_str::<String>(v)
        {
            return s;
        }
        let inner = &v[1..v.len() - 1];
        if bytes[0] == b'\'' {
            return inner.replace("''", "'");
        }
        return inner.to_string();
    }
    v.to_string()
}

/// Splits a Markdown file into its `---` front matter (key to text) and the body.
/// Text with no front matter gives an empty map and the whole text.
pub fn split_frontmatter(text: &str) -> (BTreeMap<String, String>, String) {
    let norm = text.replace("\r\n", "\n");
    let Some(caps) = FRONTMATTER_RE.captures(&norm) else {
        return (BTreeMap::new(), text.to_string());
    };
    // Both groups of `FRONTMATTER_RE` always take part in a match, so indexing cannot fail.
    let meta_text = &caps[1];
    let body = caps[2].to_string();
    let mut meta: BTreeMap<String, String> = BTreeMap::new();
    let mut key: Option<String> = None;
    let mut style: Option<char> = None;
    let mut items: Vec<String> = Vec::new();
    let mut block: Vec<String> = Vec::new();

    let flush = |key: &mut Option<String>,
                 style: &mut Option<char>,
                 items: &mut Vec<String>,
                 block: &mut Vec<String>,
                 meta: &mut BTreeMap<String, String>| {
        let Some(k) = key.clone() else {
            return;
        };
        if !items.is_empty() {
            meta.insert(k, items.join(", "));
        } else if *style == Some('|') {
            meta.insert(k, block.join("\n").trim_matches('\n').to_string());
        } else if !block.is_empty() {
            let joined: Vec<String> = block
                .iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
            meta.insert(k, joined.join(" "));
        }
    };

    for line in meta_text.split('\n') {
        if line.trim_start().starts_with('#') && style.is_none() {
            continue;
        }
        if let Some(km) = KEY_LINE_RE.captures(line) {
            flush(&mut key, &mut style, &mut items, &mut block, &mut meta);
            let new_key = km[1].to_string();
            key = Some(new_key.clone());
            items = Vec::new();
            block = Vec::new();
            let value = km.get(2).map_or("", |m| m.as_str()).trim().to_string();
            if value.chars().next().is_some_and(|c| c == '|' || c == '>') {
                style = value.chars().next();
            } else {
                style = None;
                let u = unquote(&value);
                meta.insert(new_key, u.clone());
                if !value.is_empty() {
                    block = vec![u];
                }
            }
            continue;
        }
        let Some(k) = key.as_ref() else {
            continue;
        };
        if let Some(lm) = ITEM_LINE_RE.captures(line)
            && style.is_none()
            && meta.get(k) == Some(&String::new())
        {
            items.push(unquote(lm[1].trim()));
            continue;
        }
        if line.starts_with(' ')
            || line.starts_with('\t')
            || (style.is_some() && line.trim().is_empty())
        {
            if style == Some('|') {
                block.push(line.trim().to_string());
            } else {
                block.push(line.to_string());
            }
        }
    }
    flush(&mut key, &mut style, &mut items, &mut block, &mut meta);
    (meta, body)
}

/// The private `owner.md` rules file, only for the `owner` profile and only when it exists.
pub fn owner_overlay(home: &Path, profile: Profile) -> Option<PathBuf> {
    let f = home.join(OWNER_MD);
    if profile == Profile::Owner && f.is_file() {
        Some(f)
    } else {
        None
    }
}

fn has_preset_rules(home: &Path, profile: Profile) -> bool {
    !presets::rules_text(&claude_dir(), &presets::enabled_quiet(home, profile)).is_empty()
}

/// The rules for Cursor and Opencode: the core, the enabled presets, then the private overlay.
pub fn rules_text(home: &Path, profile: Profile) -> String {
    let mut text = read_text(&claude_dir().join("core").join("rules.md")).unwrap_or_default();
    let on = presets::enabled(home, profile);
    let extra = presets::rules_text(&claude_dir(), &on);
    if !extra.is_empty() {
        text = format!("{}\n\n{}\n", text.trim_end_matches('\n'), extra);
    }
    if let Some(overlay) = owner_overlay(home, profile) {
        format!(
            "{}\n\n{}",
            text.trim_end_matches('\n'),
            read_text(&overlay).unwrap_or_default()
        )
    } else {
        text
    }
}

/// The text as a YAML value, double-quoted only when plain YAML would misread it.
pub fn yaml_str(v: &str) -> String {
    if v.contains('\n')
        || v.contains(": ")
        || v.contains(" #")
        || (!v.is_empty() && v.trim() != v)
        || v.chars()
            .next()
            .is_some_and(|c| "!&*?|>%@`'\"[]{},#-".contains(c))
    {
        serde_json::to_string(v).unwrap_or_default()
    } else {
        v.to_string()
    }
}

/// A Cursor `.mdc` rule file that always applies, with the given description and body.
pub fn mdc(description: &str, body: &str) -> String {
    format!("---\ndescription: {description}\nalwaysApply: true\n---\n{body}")
}

/// The `generated-by` comment that opens a generated file and names its sources.
pub fn stamp(srcs: &[&str]) -> String {
    let edit = if srcs.len() == 1 {
        "that file"
    } else {
        "those files"
    };
    format!(
        "<!-- {} (agent-config) from {}. Edit {}, then run agent-config again. -->\n\n",
        MARK,
        srcs.join(" and "),
        edit
    )
}

/// The SHA-256 of the text, in lowercase hex.
pub fn sha(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    format!("{:x}", h.finalize())
}

/// One setting, or an empty string. First match wins: the plugin option for hooks
/// (`CLAUDE_PLUGIN_OPTION_<NAME>`), then the plugin data `config` file (`ensure` saves the options
/// there, for the status line and skill calls), then `~/.config/dotfiles/settings` (the old setup).
pub fn setting(home: &Path, name: &str) -> String {
    if let Ok(v) = env::var(format!("CLAUDE_PLUGIN_OPTION_{name}"))
        && !v.is_empty()
    {
        return v;
    }
    let v = config_value(&plugin_data_dir(home).join("config"), name);
    if !v.is_empty() {
        return v;
    }
    config_value(&home.join(SETTINGS), name)
}

/// The last `NAME=value` line of a `KEY=value` file, with one pair of double quotes taken off.
/// A missing file or name gives an empty string.
pub fn config_value(path: &Path, name: &str) -> String {
    let Ok(data) = fs::read(path) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&data);
    let mut value = String::new();
    for line in text.split('\n') {
        if line.starts_with(&format!("{name}=")) {
            let v = &line[name.len() + 1..];
            value = v.trim_end().to_string();
            if value.starts_with('"') && value.ends_with('"') && value.len() >= 2 {
                value = value[1..value.len() - 1].to_string();
            }
        }
    }
    value
}

/// The text to paste into Cursor User Rules: the Cursor note, the rules and the reply style.
pub fn user_rules_text(home: &Path, profile: Profile) -> String {
    let mut text = format!("{}{}", CURSOR_NOTE, rules_text(home, profile));
    if let Some((name, _, body)) = output_style(home) {
        text = format!(
            "{}\n\n# Reply style: {}\n\n{}",
            text.trim_end_matches('\n'),
            name,
            body
        );
    }
    text
}

/// The settings Claude Code runs with (`~/.claude/settings.json`): the source of the permission
/// rules and the output style that Cursor and Opencode get. A missing or broken file gives `{}`.
pub fn built_settings(home: &Path) -> Value {
    load_json(&home.join(LIVE_REL)).unwrap_or(serde_json::json!({}))
}

/// The output style name without a plugin prefix: `ps:ELI5` is the `ELI5` style of the plugin.
fn style_stem(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, n)| n)
}

/// The active output style as (name, file, body), or `None` when the style is `default` or not found.
pub fn output_style(home: &Path) -> Option<(String, PathBuf, String)> {
    let style_name = built_settings(home)
        .get("outputStyle")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let name = match style_name {
        Some(s) if s.to_lowercase() != "default" => s,
        _ => return None,
    };
    let dir = claude_dir().join("output-styles");
    let entries = fs::read_dir(&dir).ok()?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("md"))
        .collect();
    files.sort();
    let stem = style_stem(&name);
    for f in files {
        let (meta, body) = split_frontmatter(&fs::read_to_string(&f).unwrap_or_default());
        let cname = meta.get("name").cloned().unwrap_or_default();
        if f.file_stem().and_then(|s| s.to_str()) == Some(stem) || cname == stem {
            return Some((stem.to_string(), f, body.trim_start().to_string()));
        }
    }
    None
}

// Writers
/// Writes the file through a temp file and a rename, so a reader never sees half a file.
/// It creates missing folders and sets `mode` (else keeps the old mode, or 0644 for a new file).
///
/// # Errors
///
/// Returns an error when the folder, the temp file, the write, the mode change or the rename fails.
pub fn atomic_write(path: &Path, text: &str, mode: Option<u32>) -> io::Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut builder = tempfile::Builder::new();
    let prefix = format!(
        ".{}.",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("tmp")
    );
    builder.prefix(&prefix);
    let mut nt = builder.tempfile_in(parent)?;
    nt.write_all(text.as_bytes())?;
    nt.flush()?;
    #[cfg(not(unix))]
    let _ = mode;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(nt.path())?.permissions();
        if let Some(m) = mode {
            perms.set_mode(m);
        } else if path.exists() {
            if let Ok(md) = fs::metadata(path) {
                perms = md.permissions();
            }
        } else {
            perms.set_mode(0o644);
        }
        fs::set_permissions(nt.path(), perms)?;
    }
    nt.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Writes a side file (a sidecar list, the last build) and warns when it cannot.
fn write_or_warn(path: &Path, text: &str, mode: Option<u32>) {
    if let Err(e) = atomic_write(path, text, mode) {
        warn(&format!("could not write {}: {e}", tilde(path)));
    }
}

/// Writes a generated file unless it already matches. A file that is a link or has no
/// `generated-by` marker is the user's and is left alone with a warning. Honors the dry run.
pub fn write_generated(path: &Path, text: &str, mode: Option<u32>) {
    let is_sym = is_symlink(path);
    let has_mark = read_text(path).is_some_and(|t| has_mark(&t));
    if is_sym || (path.exists() && !has_mark) {
        warn(&format!(
            "{} exists and is not ours, left untouched",
            tilde(path)
        ));
        return;
    }
    if path.exists()
        && let Some(old) = read_text(path)
        && old == text
    {
        let same_mode = mode.is_none_or(|m| {
            fs::metadata(path).is_ok_and(|md| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    md.permissions().mode() & 0o777 == m
                }
                #[cfg(not(unix))]
                {
                    let _ = (m, md);
                    true
                }
            })
        });
        if mode.is_none() || same_mode {
            skip(&tilde(path));
            return;
        }
    }
    if dry() {
        info(&format!("would write {}", tilde(path)));
        return;
    }
    match atomic_write(path, text, mode) {
        Ok(()) => wrote(&format!("wrote {}", tilde(path))),
        Err(e) => warn(&format!("could not write {}: {e}", tilde(path))),
    }
}

/// Deletes a generated file (one with the `generated-by` marker, not a link) and says why.
pub fn remove_generated(path: &Path, why: &str) {
    let is_sym = is_symlink(path);
    let has_mark = read_text(path).is_some_and(|t| has_mark(&t));
    if path.is_file() && !is_sym && has_mark {
        if dry() {
            info(&format!("would remove {}", tilde(path)));
            return;
        }
        let _ = fs::remove_file(path);
        ok(&format!("removed {} ({})", tilde(path), why));
    }
}

/// A JSON object from the file; an empty object when the file is missing, `None` when it is not
/// valid JSON or not an object.
pub fn load_json(path: &Path) -> Option<Value> {
    if !path.exists() {
        return Some(serde_json::json!({}));
    }
    let data = fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&data).ok()?;
    if v.is_object() { Some(v) } else { None }
}

/// Saves `new` over `old` when they differ, after a timestamped `.bak` copy of the old file.
/// `private` makes the file mode 0600. A link is left alone. Honors the dry run.
pub fn save_json(path: &Path, old: &Value, new: &Value, private: bool) {
    if new == old {
        skip(&tilde(path));
        return;
    }
    if is_symlink(path) {
        warn(&format!(
            "{} is a symlink (yours), left untouched",
            tilde(path)
        ));
        return;
    }
    if dry() {
        info(&format!("would update {}", tilde(path)));
        return;
    }
    if path.exists() {
        // A failed backup stops the write: the old file may be the only copy.
        if let Err(e) = fs::copy(
            path,
            backup_path(path, u64::try_from(paths::unix_now()).unwrap_or(0)),
        ) {
            warn(&format!(
                "could not back up {}: {e}; left untouched",
                tilde(path)
            ));
            return;
        }
    }
    let mode = if private { Some(0o600) } else { None };
    match atomic_write(path, &dump(new), mode) {
        Ok(()) => wrote(&format!("updated {}", tilde(path))),
        Err(e) => warn(&format!("could not write {}: {e}", tilde(path))),
    }
}

/// A free `<file>.bak-<ts>` name next to `path`. A second save in the same second gets
/// `-1`, `-2` and so on, so it never overwrites the backup of the first.
pub fn backup_path(path: &Path, ts: u64) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let mut bak = path.with_file_name(format!("{name}.bak-{ts}"));
    let mut n = 0;
    while bak.symlink_metadata().is_ok() {
        n += 1;
        bak = path.with_file_name(format!("{name}.bak-{ts}-{n}"));
    }
    bak
}

// MCP
/// True when Cursor MCP servers are on (`DOTFILES_MCP`, else the `CURSOR_MCP` setting).
pub fn mcp_wanted(home: &Path) -> bool {
    let v = env::var("DOTFILES_MCP")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let v = if v.is_empty() {
        setting(home, "CURSOR_MCP").trim().to_lowercase()
    } else {
        v
    };
    matches!(v.as_str(), "1" | "on" | "yes" | "true")
}
/// True when Opencode MCP servers are on (`DOTFILES_MCP`, else the `OPENCODE_MCP` setting).
pub fn opencode_mcp_wanted(home: &Path) -> bool {
    let v = env::var("DOTFILES_MCP")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let v = if v.is_empty() {
        setting(home, "OPENCODE_MCP").trim().to_lowercase()
    } else {
        v
    };
    matches!(v.as_str(), "1" | "on" | "yes" | "true")
}

// Cursor parts
/// Writes the Cursor rule files in `~/.cursor/rules` (core rules and reply style), or only checks
/// them when the rules were pasted into Cursor User Rules.
pub fn cursor_rules(home: &Path, profile: Profile) {
    let rules = home.join(".cursor").join("rules");
    let mark = home.join(USER_RULES_MARK);
    if mark.exists() {
        for f in ["claude-global.mdc", "claude-output-style.mdc"] {
            remove_generated(&rules.join(f), "the rules are in Cursor User Rules");
        }
        if read_text(&mark).unwrap_or_default().trim() == sha(&user_rules_text(home, profile)) {
            skip("Cursor User Rules (pasted in Cursor Settings)");
        } else {
            warn(
                "the rules changed. Run cursor-rules, then paste in Cursor Settings > Rules > User Rules",
            );
        }
        return;
    }
    let overlay = owner_overlay(home, profile);
    let (desc, mode) = if overlay.is_some() {
        (
            "Global rules from the ps plugin (plugins/ps/core/rules.md) and the owner's private rules",
            Some(0o600),
        )
    } else {
        if profile == Profile::Owner {
            warn(
                "no ~/.config/dotfiles/owner.md, so the Cursor rule has no owner-only rules. Add them with: dots settings",
            );
        }
        (
            "Global rules from the ps plugin (plugins/ps/core/rules.md)",
            None,
        )
    };
    let mut src_labels: Vec<&str> = vec!["plugins/ps/core/rules.md"];
    if has_preset_rules(home, profile) {
        src_labels.push("plugins/ps/presets");
    }
    if overlay.is_some() {
        src_labels.push("~/.config/dotfiles/owner.md");
    }
    let body = format!(
        "{}{}{}",
        stamp(&src_labels),
        CURSOR_NOTE,
        rules_text(home, profile)
    );
    write_generated(&rules.join("claude-global.mdc"), &mdc(desc, &body), mode);

    let target = rules.join("claude-output-style.mdc");
    let Some((name, style_file, sbody)) = output_style(home) else {
        remove_generated(&target, "its source is gone");
        return;
    };
    let from = format!(
        "plugins/ps/output-styles/{}",
        style_file.file_name().unwrap_or_default().to_string_lossy()
    );
    let body = format!("{}# Reply style: {name}\n\n{sbody}", stamp(&[&from]));
    write_generated(
        &target,
        &mdc(
            &format!("Reply style \"{name}\" (Claude outputStyle)"),
            &body,
        ),
        None,
    );
}

/// The `.md` files directly in `dir`, sorted. A missing folder gives none.
fn md_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    files.sort();
    files
}

/// What a harness needs to turn one `plugins/ps/agents/*.md` into its own agent file.
struct AgentSrc<'a> {
    /// The agent name: the front matter `name`, else the file name.
    name: &'a str,
    meta: &'a BTreeMap<String, String>,
    /// The tools the agent lists.
    tools: BTreeSet<&'a str>,
}

/// Writes `<dst>/<name>.md` for each `plugins/ps/agents/*.md` (its front matter from `front`) and removes
/// generated files in `dst` whose source is gone.
fn sync_agents(dst: &Path, front: impl Fn(&AgentSrc<'_>) -> Vec<String>) {
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    for src in md_files(&claude_dir().join("agents")) {
        let file = src
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if file == "README.md" {
            continue;
        }
        let (meta, body) = split_frontmatter(&fs::read_to_string(&src).unwrap_or_default());
        let name = meta
            .get("name")
            .cloned()
            .unwrap_or_else(|| src.file_stem().unwrap_or_default().to_string_lossy().into());
        let tools = meta.get("tools").map_or_else(BTreeSet::new, |t| {
            t.split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect()
        });
        let lines = front(&AgentSrc {
            name: &name,
            meta: &meta,
            tools,
        });
        let text = format!(
            "---\n{}\n---\n{}{}",
            lines.join("\n"),
            stamp(&[&format!("plugins/ps/agents/{file}")]),
            body.trim_start()
        );
        wanted.insert(format!("{name}.md"));
        write_generated(&dst.join(format!("{name}.md")), &text, None);
    }
    for f in md_files(dst) {
        if !wanted.contains(f.file_name().unwrap_or_default().to_string_lossy().as_ref()) {
            remove_generated(&f, "its source is gone");
        }
    }
}

/// Writes `~/.cursor/agents/<name>.md` from `plugins/ps/agents/*.md` and removes generated ones whose source is gone.
pub fn cursor_agents(home: &Path) {
    sync_agents(&home.join(".cursor").join("agents"), |a| {
        let mut lines = vec![format!("name: {}", a.name)];
        if let Some(desc) = a.meta.get("description") {
            lines.push(format!("description: {}", yaml_str(desc)));
        }
        lines.push("model: inherit".to_string());
        if !a.tools.is_empty() && !a.tools.iter().any(|t| WRITE_TOOLS.contains(t)) {
            lines.push("readonly: true".to_string());
        }
        lines
    });
}

/// The text as one shell word: as it is when it holds only safe characters, else in single quotes
/// with each `'` written as `'\''`. The one input is the guard path in `~/.cursor/hooks.json`.
fn shlex_quote(s: &str) -> String {
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".,/:=_-@%+".contains(&b))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// One hook entry of ours in `hooks.json`. The field order is the key order in the file.
#[derive(Serialize)]
struct HookEntry {
    command: String,
    timeout: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    matcher: Option<&'static str>,
}

/// The events the guard hooks into: (event, `guard_cursor` mode, tool matcher).
///
/// `tool` mode runs the shared checks G14-G17 (`src/bin/guard_cursor.rs`). preToolUse carries the
/// deny checks for the shell, read and grep tools; beforeShellExecution and beforeMCPExecution
/// carry G16, because Cursor enforces `ask` only on those two (docs: cursor.com/docs/hooks).
/// beforeReadFile carries G15 for reads with the documented `file_path`, so a renamed
/// `tool_input` key on preToolUse cannot skip the secrets check.
const HOOK_EVENTS: [(&str, &str, Option<&str>); 9] = [
    ("beforeSubmitPrompt", "prompt", None),
    ("subagentStart", "subagent", None),
    ("preToolUse", "subagent", Some("^(Task|Subagent|mcp_task)$")),
    ("preToolUse", "tool", Some("^(Shell|Read|Grep)$")),
    ("beforeShellExecution", "tool", None),
    ("beforeMCPExecution", "tool", None),
    ("beforeReadFile", "tool", None),
    ("preCompact", "compact", None),
    ("afterAgentResponse", "response", None),
];

/// True for a hook entry that runs our `guard_cursor`.
pub(crate) fn is_guard_hook(entry: &Value) -> bool {
    entry
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| c.contains("guard_cursor"))
}

/// The files of the Cursor plugin that are made from other files, as (path in the plugin folder,
/// text): `rules/ps-core.mdc` from the core rules, `rules/<preset>.mdc` from each preset (all
/// `alwaysApply`; Cursor turns them on and off in its own settings), and
/// `hooks/cursor-hooks.json` with the guard on every event of `HOOK_EVENTS`.
pub fn port_files(plugin: &Path) -> Vec<(PathBuf, String)> {
    let mdc = |desc: &str, body: &str| {
        format!(
            "---\ndescription: {}\nalwaysApply: true\n---\n<!-- Made by `agent-config ports` from the ps plugin. Do not edit. -->\n{}\n",
            yaml_str(&desc.replace('\n', " ")),
            body.trim()
        )
    };
    let mut out = Vec::new();
    if let Some(core) = read_text(&plugin.join("core").join("rules.md")) {
        out.push((
            PathBuf::from("rules/ps-core.mdc"),
            mdc("Global rules from the ps plugin", &core),
        ));
    }
    for n in presets::ALL {
        let Some(text) = read_text(&plugin.join("presets").join(n).join("rules.md")) else {
            continue;
        };
        let (front, body) = split_frontmatter(&text);
        let desc = front
            .get("description")
            .cloned()
            .unwrap_or_else(|| n.to_string());
        out.push((PathBuf::from(format!("rules/{n}.mdc")), mdc(&desc, &body)));
    }
    let mut hooks = serde_json::Map::new();
    for (event, mode, matcher) in HOOK_EVENTS {
        let command =
            format!("sh \"${{CURSOR_PLUGIN_ROOT}}/bin/rust-bin\" --hook guard_cursor {mode}");
        let entry = serde_json::to_value(HookEntry {
            command,
            timeout: 10,
            matcher,
        })
        .unwrap_or_default();
        if let Some(list) = hooks
            .entry(event)
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
        {
            list.push(entry);
        }
    }
    let doc = serde_json::json!({"version": 1, "hooks": hooks});
    out.push((
        PathBuf::from("hooks/cursor-hooks.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&doc).unwrap_or_default()
        ),
    ));
    out
}

/// Write the Cursor plugin files (`port_files`), or with `check` only say which are stale.
/// Returns 1 when `check` finds a stale file.
pub fn cmd_ports(check: bool) -> i32 {
    let plugin = claude_dir();
    let mut stale = 0;
    for (rel, text) in port_files(&plugin) {
        let path = plugin.join(&rel);
        if read_text(&path).as_deref() == Some(text.as_str()) {
            continue;
        }
        if check {
            warn(&format!(
                "{} is stale: run agent-config ports",
                rel.display()
            ));
            stale += 1;
            continue;
        }
        if !dry() {
            if let Some(dir) = path.parent() {
                let _ = fs::create_dir_all(dir);
            }
            if fs::write(&path, &text).is_err() {
                warn(&format!("could not write {}", tilde(&path)));
                continue;
            }
        }
        ok(&format!("wrote {}", rel.display()));
    }
    if let Ok(entries) = fs::read_dir(plugin.join("rules")) {
        let want: Vec<PathBuf> = port_files(&plugin)
            .into_iter()
            .map(|(r, _)| plugin.join(r))
            .collect();
        for e in entries.filter_map(Result::ok) {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "mdc") && !want.contains(&p) {
                if check {
                    warn(&format!(
                        "{} has no source: run agent-config ports",
                        tilde(&p)
                    ));
                    stale += 1;
                } else if dry() || fs::remove_file(&p).is_ok() {
                    ok(&format!("removed {}", tilde(&p)));
                }
            }
        }
    }
    i32::from(stale > 0)
}

/// Puts the guard hook entries into `~/.cursor/hooks.json`, replacing our old ones and keeping the user's.
pub fn cursor_hooks(home: &Path) {
    let path = home.join(".cursor").join("hooks.json");
    let Some(old) = load_json(&path) else {
        if path.exists() {
            warn(&format!(
                "{} is not valid JSON, left untouched",
                tilde(&path)
            ));
        }
        return;
    };
    // Edit a copy of the file's own map, so every other key keeps its place and bytes.
    let Value::Object(mut doc) = old.clone() else {
        warn(&format!(
            "{} is not a JSON object, left untouched",
            tilde(&path)
        ));
        return;
    };
    doc.entry("version").or_insert(serde_json::json!(1));
    let Value::Object(hooks) = doc.entry("hooks").or_insert_with(|| serde_json::json!({})) else {
        warn(&format!(
            "{} has a non-object `hooks`, left untouched",
            tilde(&path)
        ));
        return;
    };
    // drop our entries, and note where the first of them sat
    let mut slots: BTreeMap<String, usize> = BTreeMap::new();
    let events: Vec<String> = hooks.keys().cloned().collect();
    for event in events {
        let entries = hooks
            .get(&event)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let Some(first) = entries.iter().position(is_guard_hook) {
            slots.insert(event.clone(), first);
        }
        let kept: Vec<Value> = entries.into_iter().filter(|e| !is_guard_hook(e)).collect();
        if kept.is_empty() {
            hooks.remove(&event);
        } else {
            hooks.insert(event, Value::Array(kept));
        }
    }
    let guard = guard_path();
    if guard.is_file() {
        let q = shlex_quote(guard.to_str().unwrap_or(""));
        let mut placed: BTreeMap<&str, usize> = BTreeMap::new();
        for (event, mode, matcher) in HOOK_EVENTS {
            let command = format!("test -r {q} || exit 0; sh {q} --hook guard_cursor {mode}");
            let entry = serde_json::to_value(HookEntry {
                command,
                timeout: 10,
                matcher,
            })
            .unwrap_or_default();
            let Some(entries) = hooks
                .entry(event)
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
            else {
                continue;
            };
            // an event can hold several of our entries: each goes after the ones placed before it
            let done = placed.entry(event).or_insert(0);
            let idx = slots.get(event).map_or(entries.len(), |s| s + *done);
            *done += 1;
            entries.insert(idx.min(entries.len()), entry);
        }
    }
    save_json(&path, &old, &Value::Object(doc), false);
}

/// Adds the servers of `cursor/mcp.json` that are missing from `~/.cursor/mcp.json`. Opt-in.
pub fn cursor_mcp(home: &Path) {
    if !mcp_wanted(home) {
        info("MCP servers from cursor/mcp.json are opt-in: turn on Cursor MCP in dots settings");
        return;
    }
    let ours = load_json(&cursor_src_dir().join("mcp.json"))
        .unwrap_or(serde_json::json!({}))
        .get("mcpServers")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    let path = home.join(".cursor").join("mcp.json");
    let Some(old) = load_json(&path) else {
        if path.exists() {
            warn(&format!(
                "{} is not valid JSON, left untouched",
                tilde(&path)
            ));
        }
        return;
    };
    let mut new = old.clone();
    let Some(new_obj) = new.as_object_mut() else {
        warn(&format!(
            "{} is not a JSON object, left untouched",
            tilde(&path)
        ));
        return;
    };
    let servers = new_obj
        .entry("mcpServers".to_string())
        .or_insert(serde_json::json!({}));
    if let Some(servers) = servers.as_object_mut()
        && let Some(omap) = ours.as_object()
    {
        for (name, cfg) in omap {
            servers.entry(name.clone()).or_insert(cfg.clone());
        }
    }
    save_json(&path, &old, &new, false);
}

/// A Claude permission rule as a Cursor CLI rule (`Shell(cmd)`, `Read(path)`), or `None` when Cursor has no match.
pub fn translate_permission(rule: &str, kind: &str) -> Option<String> {
    let (tool, arg) = split_rule(rule)?;
    match tool {
        "Bash" => Some(match parse_bash(arg)? {
            BashRule::Prefix(cmd) => format!("Shell({cmd})"),
            BashRule::Exact { exe, rest } => format!("Shell({exe}:{rest})"),
        }),
        "Read" => Some(format!("Read({})", rule_path(arg, kind))),
        "Edit" | "Write" => Some(format!("Write({})", rule_path(arg, kind))),
        "WebFetch" => arg
            .strip_prefix("domain:")
            .map(|d| format!("WebFetch({d})")),
        _ => None,
    }
}

/// A Claude rule `Tool(arg)` as (tool, arg).
fn split_rule(rule: &str) -> Option<(&str, &str)> {
    let caps = RULE_RE.captures(rule.trim())?;
    // The captures borrow `rule.trim()`, which lives as long as `rule`.
    Some((caps.get(1)?.as_str(), caps.get(2)?.as_str()))
}

/// The two forms of a Bash rule that both harnesses can express.
enum BashRule {
    /// `git status:*` or `git status *`: the command and anything after it.
    Prefix(String),
    /// `git push origin main`: the program and its exact arguments.
    Exact { exe: String, rest: String },
}

/// The Bash rule argument as a `BashRule`, or `None` when it uses a wildcard in the middle or is empty.
fn parse_bash(arg: &str) -> Option<BashRule> {
    if WILDCARD_END_RE.is_match(arg) {
        let cmd = WILDCARD_END_RE.replace(arg, "").trim().to_string();
        return (!cmd.is_empty() && !cmd.contains('*')).then_some(BashRule::Prefix(cmd));
    }
    let trimmed = arg.trim();
    let (exe, rest) = trimmed.split_once(' ').unwrap_or((trimmed, ""));
    let (exe, rest) = (exe.trim(), rest.trim());
    (!exe.is_empty() && !rest.is_empty() && !arg.contains('*')).then(|| BashRule::Exact {
        exe: exe.to_string(),
        rest: rest.to_string(),
    })
}

/// A path of a Read, Edit or Write rule. A deny rule on a relative path matches it anywhere.
fn rule_path(arg: &str, kind: &str) -> String {
    let path = arg.strip_prefix("./").unwrap_or(arg);
    if kind == "deny" && !path.starts_with('/') && !path.starts_with('~') && !path.starts_with("**")
    {
        format!("**/{path}")
    } else {
        path.to_string()
    }
}

/// The `statusLine` entry of `cli-config.json`. The field order is the key order in the file.
#[derive(Serialize)]
struct StatusLine {
    #[serde(rename = "type")]
    kind: &'static str,
    command: &'static str,
    padding: u32,
}

/// The strings of a JSON array; anything else in it, or a value that is no array, adds nothing.
fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(String::from))
        .collect()
}

/// Merges translated permissions, the no-attribution flags and the status line into
/// `~/.cursor/cli-config.json`. Rules it added before are tracked in a sidecar file.
///
/// # Errors
///
/// Returns a [`ConfigError`] when a permission list or a part of `cli-config.json` that agent-config
/// edits has the wrong JSON type (not a list, not an object).
pub fn cursor_cli_config(home: &Path) -> Result<(), ConfigError> {
    let path = home.join(".cursor").join("cli-config.json");
    let Some(old) = load_json(&path) else {
        if path.exists() {
            warn(&format!(
                "{} is not valid JSON, left untouched",
                tilde(&path)
            ));
        }
        return Ok(());
    };
    // Edit a copy of the file's own map, so every other key keeps its place and bytes.
    let Value::Object(mut doc) = old.clone() else {
        return Err(ConfigError::NotAnObject("cli-config.json"));
    };
    doc.entry("version").or_insert(serde_json::json!(1));
    doc.entry("editor")
        .or_insert(serde_json::json!({"vimMode": false}));
    let src = built_settings(home);
    let side = home.join(".cursor").join(MANAGED);
    let managed = load_json(&side)
        .filter(Value::is_object)
        .unwrap_or(serde_json::json!({}));
    let mut added: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let Value::Object(perms) = doc.entry("permissions").or_insert(serde_json::json!({})) else {
        return Err(ConfigError::NotAnObject("permissions in cli-config.json"));
    };
    for kind in ["allow", "deny"] {
        let Some(have) = perms
            .entry(kind)
            .or_insert(serde_json::json!([]))
            .as_array_mut()
        else {
            return Err(ConfigError::NotAList(kind));
        };
        let rules = strings(src.get("permissions").and_then(|p| p.get(kind)));
        let want: Vec<String> = rules
            .iter()
            .filter_map(|r| translate_permission(r, kind))
            .collect();
        let prev: BTreeSet<String> = strings(managed.get(kind)).into_iter().collect();
        let mut kept: Vec<String> = have
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        kept.retain(|r| want.contains(r) || !prev.contains(r));
        for m in &want {
            if !kept.contains(m) {
                kept.push(m.clone());
            }
        }
        *have = kept.into_iter().map(Value::String).collect();
        added.insert(kind.to_string(), want);
    }
    // attribution
    let Some(attr) = doc
        .entry("attribution")
        .or_insert(serde_json::json!({}))
        .as_object_mut()
    else {
        return Err(ConfigError::NotAnObject("attribution in cli-config.json"));
    };
    for flag in ["attributeCommitsToAgent", "attributePRsToAgent"] {
        attr.insert(flag.to_string(), Value::Bool(false));
    }
    // statusLine: the Rust `statusline` bin, through the plugin data launcher (`LAUNCHER`)
    let launcher = plugin_data_dir(home).join("bin").join("rust-bin");
    // Older runs wrote `~/.claude/statusline.sh` (gone), then ran the old `~/.claude/hooks`
    // launcher or the data folder of the old plugin name: replace those, keep any other command.
    let old_statusline = doc.get("statusLine").is_some_and(|s| {
        s.get("command").and_then(Value::as_str).is_some_and(|c| {
            c.contains("statusline.sh")
                || c == "bash ~/.claude/hooks/rust-bin statusline"
                || c == "sh ~/.claude/hooks/rust-bin statusline"
                || c == "sh ~/.claude/plugins/data/ps-agent-kit/bin/rust-bin statusline"
        })
    });
    if (!doc.contains_key("statusLine") || old_statusline) && launcher.exists() {
        let line = StatusLine {
            kind: "command",
            command: STATUSLINE_CMD,
            padding: 0,
        };
        doc.insert(
            "statusLine".to_string(),
            serde_json::to_value(line).unwrap_or_default(),
        );
    }
    let new = Value::Object(doc);
    save_json(&path, &old, &new, true);
    // sidecar
    if !dry()
        && let Some(after) = load_json(&path)
        && after == new
        && managed != serde_json::to_value(&added).ok().unwrap_or(Value::Null)
    {
        write_or_warn(
            &side,
            &(serde_json::to_string_pretty(&added).unwrap_or_default() + "\n"),
            None,
        );
    }
    Ok(())
}

// Opencode
/// Writes `~/.config/opencode/agents/<name>.md` from `plugins/ps/agents/*.md` and removes generated ones whose source is gone.
pub fn opencode_agents(home: &Path) {
    sync_agents(&home.join(".config").join("opencode").join("agents"), |a| {
        let mut lines = Vec::new();
        if let Some(desc) = a.meta.get("description") {
            lines.push(format!("description: {}", yaml_str(desc)));
        }
        lines.push("mode: subagent".to_string());
        lines.push("permission:".to_string());
        // Bash alone does not count here: Opencode's `edit` permission covers file edits only.
        if !["Write", "Edit", "MultiEdit", "NotebookEdit"]
            .iter()
            .any(|t| a.tools.contains(t))
        {
            lines.push("  edit: deny".to_string());
        }
        lines.push("  skill: allow".to_string());
        lines
    });
}

/// The guard plugin text (`opencode_plugin.ts.tmpl`) with the launcher path filled in.
const OPENCODE_PLUGIN: &str = include_str!("opencode_plugin.ts.tmpl");

/// Write `~/.config/opencode/plugins/dots-guard.ts`: Opencode's before-tool hook runs the Rust guard
/// (`rust-bin --hook guard pretool`) and a deny or ask throws, which blocks the call. A file with
/// that name and no `generated-by` marker is the user's and stays. Without the launcher the generated
/// plugin is removed.
pub fn opencode_plugin(home: &Path) {
    let path = home
        .join(".config")
        .join("opencode")
        .join("plugins")
        .join("dots-guard.ts");
    let guard = guard_path();
    if !guard.is_file() {
        remove_generated(&path, "the guard launcher is missing");
        return;
    }
    // a JSON string is a valid TypeScript string literal
    let literal = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let sh = plugin_sh(sys::os::is_windows(), sys::os::which("sh"));
    let text = OPENCODE_PLUGIN
        .replace("__RUST_BIN__", &literal(&guard.to_string_lossy()))
        .replace("__SH__", &literal(&sh));
    write_generated(&path, &text, None);
}

/// superlite (github `iha2/superlite`) in Cursor and Opencode follows the Claude Code switch:
/// `enabledPlugins["superlite@superlite-dev"]` in the built `~/.claude/settings.json` (not the repo
/// base: plugins live in the private layer).
pub const SUPERLITE_PLUGIN: &str = "superlite@superlite-dev";
/// The git source of the Cursor clone. `DOTS_SUPERLITE_REPO` overrides it (tests).
pub const SUPERLITE_REPO: &str = "https://github.com/iha2/superlite.git";
/// The Opencode plugin spec (its install guide, V1 `plugin` and V2 `plugins` key).
pub const SUPERLITE_OPENCODE: &str = "superlite@git+https://github.com/iha2/superlite.git";

/// True when Claude Code has superlite on.
pub fn superlite_wanted(home: &Path) -> bool {
    load_json(&home.join(".claude").join("settings.json"))
        .and_then(|s| s.get("enabledPlugins")?.get(SUPERLITE_PLUGIN)?.as_bool())
        == Some(true)
}

fn superlite_repo() -> String {
    env::var("DOTS_SUPERLITE_REPO")
        .ok()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| SUPERLITE_REPO.to_string())
}

/// `git -C dir args`, its stdout when it exited 0.
fn git_in(dir: &Path, args: &[&str]) -> Option<String> {
    gitutil::git_out(Some(dir), args)
}

/// The Cursor plugin folder of superlite. Cursor loads a real folder there; a symlink to a folder
/// outside `~/.cursor/plugins/local` is skipped, so this is a clone, not a link.
pub fn cursor_superlite_dir(home: &Path) -> PathBuf {
    home.join(".cursor")
        .join("plugins")
        .join("local")
        .join("superlite")
}

/// True when `dir` is our clone: a git folder whose origin is the superlite repo.
pub fn is_superlite_clone(dir: &Path) -> bool {
    dir.join(".git").exists()
        && git_in(dir, &["remote", "get-url", "origin"]).is_some_and(|u| u == superlite_repo())
}

/// Cursor: clone superlite into the local plugin folder, or fast-forward it; remove our clone when
/// superlite is off in Claude Code. A folder that is not our clone stays.
pub fn cursor_superlite(home: &Path) {
    let dir = cursor_superlite_dir(home);
    let ours = is_superlite_clone(&dir);
    if !superlite_wanted(home) {
        if ours {
            if dry() {
                info(&format!(
                    "would remove {} (superlite is off in Claude Code)",
                    tilde(&dir)
                ));
            } else if fs::remove_dir_all(&dir).is_ok() {
                ok(&format!(
                    "removed {} (superlite is off in Claude Code)",
                    tilde(&dir)
                ));
            } else {
                warn(&format!("could not remove {}", tilde(&dir)));
            }
        }
        return;
    }
    if dir.exists() && !ours {
        warn(&format!(
            "{} is not a superlite clone, left untouched",
            tilde(&dir)
        ));
        return;
    }
    if dry() {
        info(&format!(
            "would {} superlite in {}",
            if ours { "update" } else { "clone" },
            tilde(&dir)
        ));
        return;
    }
    if ours {
        let before = git_in(&dir, &["rev-parse", "HEAD"]);
        if git_in(&dir, &["pull", "-q", "--ff-only"]).is_none() {
            warn(&format!(
                "superlite update failed in {}; try: git -C {} pull",
                tilde(&dir),
                tilde(&dir)
            ));
        } else if git_in(&dir, &["rev-parse", "HEAD"]) != before {
            ok(&format!(
                "updated superlite in {} (reload Cursor)",
                tilde(&dir)
            ));
        } else {
            skip("superlite (Cursor plugin)");
        }
        return;
    }
    let _ = fs::create_dir_all(dir.parent().unwrap_or(home));
    let cloned = process::Command::new("git")
        .args(["clone", "-q", "--depth", "1", &superlite_repo()])
        .arg(&dir)
        .stdin(process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if cloned {
        ok(&format!(
            "cloned superlite into {} (reload Cursor)",
            tilde(&dir)
        ));
    } else {
        warn(&format!(
            "superlite clone failed; try: git clone {} {}",
            superlite_repo(),
            tilde(&dir)
        ));
    }
}

/// The Opencode plugin list key: `plugin` when the config already uses the V1 key, else `plugins`.
fn opencode_plugin_key(cfg: &Value) -> &'static str {
    if cfg.get("plugin").is_some_and(Value::is_array) && cfg.get("plugins").is_none() {
        "plugin"
    } else {
        "plugins"
    }
}

/// Adds the superlite spec to the Opencode plugin list when superlite is on in Claude Code, and takes
/// it out when it is off. Only the exact spec counts, so a pinned `#tag` the user wrote stays.
pub fn opencode_superlite(cfg: &mut Value, wanted: bool) {
    let Some(obj) = cfg.as_object_mut() else {
        return;
    };
    if !wanted {
        for key in ["plugin", "plugins"] {
            let Some(list) = obj.get_mut(key).and_then(Value::as_array_mut) else {
                continue;
            };
            let n = list.len();
            list.retain(|p| p.as_str() != Some(SUPERLITE_OPENCODE));
            if list.is_empty() && n > 0 {
                obj.remove(key); // the list held only ours
            }
        }
        return;
    }
    let has_one = |v: &Value| {
        v.as_str().is_some_and(|p| {
            p == SUPERLITE_OPENCODE || p.starts_with(&format!("{SUPERLITE_OPENCODE}#"))
        })
    };
    if ["plugin", "plugins"].iter().any(|k| {
        obj.get(*k)
            .and_then(Value::as_array)
            .is_some_and(|l| l.iter().any(has_one))
    }) {
        return;
    }
    let key = opencode_plugin_key(&Value::Object(obj.clone()));
    let entry = obj
        .entry(key.to_string())
        .or_insert_with(|| serde_json::json!([]));
    if let Some(list) = entry.as_array_mut() {
        list.push(Value::String(SUPERLITE_OPENCODE.to_string()));
    }
}

/// The sh the plugin starts, found when the plugin is written. The launcher is plain POSIX sh, and sh
/// starts faster than Homebrew bash. On Windows a bare name can find a program in System32 first (bash
/// there is the WSL launcher), so the plugin gets the full path of the Git Bash `sh.exe` (`usr\bin`)
/// on the PATH of agent-config, never a System32 path. Empty means the plugin starts `sh` by name: always on
/// macOS and Linux, and on Windows when no usable sh is on PATH.
fn plugin_sh(windows: bool, found: Option<PathBuf>) -> String {
    if !windows {
        return String::new();
    }
    match found {
        Some(p)
            if !p
                .to_string_lossy()
                .to_lowercase()
                .replace('\\', "/")
                .contains("/system32/") =>
        {
            p.to_string_lossy().into_owned()
        }
        _ => String::new(),
    }
}

/// A Claude permission rule as an Opencode (tool, pattern, action) triple, or `None` when Opencode has no match.
pub fn opencode_permission(rule: &str, kind: &str) -> Option<(String, String, String)> {
    let (tool, arg) = split_rule(rule)?;
    let (cat, pattern, effect) = match tool {
        "Bash" => match parse_bash(arg)? {
            BashRule::Prefix(cmd) => ("bash", format!("{cmd} *"), kind),
            BashRule::Exact { exe, rest } => ("bash", format!("{exe} {rest}"), kind),
        },
        "Read" => ("read", rule_path(arg, kind), kind),
        "Edit" | "Write" => ("edit", rule_path(arg, kind), kind),
        "SuggestPluginInstall" | "SearchPlugins" | "SuggestSkills" => {
            ("tool", tool.to_string(), "deny")
        }
        _ => return None,
    };
    Some((cat.to_string(), pattern, effect.to_string()))
}

/// Merges translated permissions and (when on) the MCP servers into `~/.config/opencode/opencode.jsonc`.
/// Rules it added before are tracked in a sidecar file.
pub fn opencode_config(home: &Path) {
    let path = home.join(".config").join("opencode").join("opencode.jsonc");
    let Some(old) = load_json(&path) else {
        if path.exists() {
            warn(&format!(
                "{} is not valid JSON, left untouched",
                tilde(&path)
            ));
        }
        return;
    };
    let mut new = old.clone();
    let Some(new_obj) = new.as_object_mut() else {
        warn(&format!(
            "{} is not a JSON object, left untouched",
            tilde(&path)
        ));
        return;
    };
    let src = built_settings(home);
    let src_perms = src
        .get("permissions")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    let perms = new_obj
        .entry("permission".to_string())
        .or_insert(serde_json::json!({}))
        .clone();
    let mut perms_obj = match perms {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    let mut want: serde_json::Map<String, Value> = serde_json::Map::new();
    for cat in ["bash", "read", "edit", "tool"] {
        want.insert(cat.to_string(), serde_json::json!({}));
    }
    for kind in ["allow", "deny"] {
        let rules = src_perms
            .get(kind)
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for r in rules {
            // Deny rules come second, so a pattern in both lists ends as a deny, as in Claude Code.
            if let Some(rulestr) = r.as_str()
                && let Some((cat, pat, effect)) = opencode_permission(rulestr, kind)
                && let Some(obj) = want
                    .entry(cat)
                    .or_insert(serde_json::json!({}))
                    .as_object_mut()
            {
                obj.insert(pat, Value::String(effect));
            }
        }
    }
    for cat in ["skill", "ask"] {
        if let Some(obj) = want
            .entry(cat.to_string())
            .or_insert(serde_json::json!({}))
            .as_object_mut()
        {
            obj.insert("*".to_string(), Value::String("allow".to_string()));
        }
    }

    let side = home.join(".config").join("opencode").join(MANAGED);
    let managed = load_json(&side).unwrap_or(serde_json::json!({}));
    let managed = if managed.is_object() {
        managed
    } else {
        serde_json::json!({})
    };
    for (cat, ours) in &want {
        let have = perms_obj
            .entry(cat.clone())
            .or_insert(serde_json::json!({}));
        if !have.is_object() {
            *have = serde_json::json!({});
        }
        let Some(have_obj) = have.as_object_mut() else {
            continue;
        };
        let ours_obj = ours.as_object().cloned().unwrap_or_default();
        // A rule we wrote before and the user left alone goes when we drop it or change its effect.
        if let Some(was) = managed.get(cat).and_then(|v| v.as_object()) {
            for (pat, eff) in was {
                if ours_obj.get(pat) != Some(eff)
                    && have_obj.get(pat).and_then(|v| v.as_str()) == eff.as_str()
                {
                    have_obj.remove(pat);
                }
            }
        }
        for (pat, eff) in ours_obj {
            if let Some(es) = eff.as_str()
                && !have_obj.contains_key(&pat)
            {
                have_obj.insert(pat, Value::String(es.to_string()));
            }
        }
    }
    if let Some(o) = new.as_object_mut() {
        o.insert("permission".to_string(), Value::Object(perms_obj));
    }
    opencode_superlite(&mut new, superlite_wanted(home));

    if opencode_mcp_wanted(home) {
        let mcp = new
            .get("mcp")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let mut mcp = if mcp.is_object() {
            mcp
        } else {
            serde_json::json!({})
        };
        let ours = load_json(&cursor_src_dir().join("mcp.json"))
            .unwrap_or(serde_json::json!({}))
            .get("mcpServers")
            .cloned()
            .unwrap_or(serde_json::json!({}));
        if let (Some(mcp_obj), Some(ours_obj)) = (mcp.as_object_mut(), ours.as_object()) {
            for (name, cfg) in ours_obj {
                if !mcp_obj.contains_key(name) {
                    if let Some(url) = cfg.get("url").and_then(|v| v.as_str()) {
                        mcp_obj.insert(
                            name.clone(),
                            serde_json::json!({"type":"remote","url":url,"enabled":true}),
                        );
                    } else {
                        mcp_obj.insert(name.clone(), cfg.clone());
                    }
                }
            }
        }
        if let Some(o) = new.as_object_mut() {
            o.insert("mcp".to_string(), mcp);
        }
    }
    save_json(&path, &old, &new, false);
    if !dry()
        && let Some(after) = load_json(&path)
        && after == new
        && managed != serde_json::to_value(&want).unwrap_or(Value::Null)
    {
        write_or_warn(
            &side,
            &(serde_json::to_string_pretty(&want).unwrap_or_default() + "\n"),
            None,
        );
    }
}

/// Writes the copper theme file and sets it in `tui.json`, unless the user already names another theme.
pub fn opencode_theme(home: &Path) {
    if setting(home, "THEME") == "plain" {
        skip("Opencode theme (THEME=plain)");
        return;
    }
    let themes = home.join(".config").join("opencode").join("themes");
    let text = include_str!("../themes/copper.json");
    let path = themes.join("copper.json");
    if read_text(&path).as_deref() == Some(text) {
        skip(&tilde(&path));
    } else if dry() {
        info(&format!("would write {}", tilde(&path)));
    } else {
        match atomic_write(&path, text, None) {
            Ok(()) => wrote(&format!("wrote {}", tilde(&path))),
            Err(e) => warn(&format!("could not write {}: {e}", tilde(&path))),
        }
    }

    let path = home.join(".config").join("opencode").join("tui.json");
    let old = if path.exists() {
        if let Some(v) = load_json(&path) {
            v
        } else {
            warn(&format!(
                "{} is not valid JSON, left untouched",
                tilde(&path)
            ));
            return;
        }
    } else {
        serde_json::json!({})
    };
    // our own file from an older layout: the palette inline plus a `_dotfiles` marker
    let legacy = old.get("_dotfiles").and_then(|d| d.get("generated")) == Some(&Value::Bool(true));
    if let Some(theme) = old.get("theme")
        && !theme.is_null()
        && theme.as_str() != Some("copper")
        && !legacy
    {
        let copperfile = home
            .join(".config")
            .join("opencode")
            .join("themes")
            .join("copper.json");
        let shown = match theme {
            Value::String(s) => s.clone(),
            other => pycompat::py_repr(other),
        };
        info(&format!(
            "{} uses your Opencode theme ({}); the copper one is in {}",
            tilde(&path),
            shown,
            tilde(&copperfile)
        ));
        return;
    }
    // keep every other key of the file; drop the markers of the older layouts
    let mut new = old.clone();
    let Some(obj) = new.as_object_mut() else {
        warn(&format!(
            "{} is not a JSON object, left untouched",
            tilde(&path)
        ));
        return;
    };
    obj.retain(|k, _| !["_dotfiles", "theme", "generated-by", "source"].contains(&k.as_str()));
    obj.entry("$schema".to_string())
        .or_insert(serde_json::json!("https://opencode.ai/tui.json"));
    obj.insert("theme".to_string(), Value::String("copper".to_string()));
    save_json(&path, &old, &new, false);
}

/// Mirrors the global Opencode config and agents into each listed project's `.opencode/` as links.
/// With no list it reads `DOTFILES_PROJECTS`, then the `OPENCODE_PROJECTS` setting.
pub fn opencode_projects(home: &Path, projects: Option<Vec<String>>) {
    let projects = projects.unwrap_or_else(|| {
        let v = env::var("DOTFILES_PROJECTS")
            .unwrap_or_default()
            .trim()
            .to_string();
        let v = if v.is_empty() {
            setting(home, "OPENCODE_PROJECTS")
        } else {
            v
        };
        v.split_whitespace()
            .map(String::from)
            .filter(|s| !s.is_empty())
            .collect()
    });
    if projects.is_empty() {
        return;
    }
    let global_cfg = home.join(".config").join("opencode").join("opencode.jsonc");
    let global_agents = home.join(".config").join("opencode").join("agents");
    for proj in projects {
        // a leading ~ means the home folder (Path.expanduser)
        let proj = if proj == "~" {
            home.to_path_buf()
        } else if let Some(rest) = proj.strip_prefix("~/") {
            home.join(rest)
        } else {
            PathBuf::from(&proj)
        };
        if !proj.is_absolute() {
            warn(&format!(
                "skipping non-absolute Opencode project path: {}",
                proj.display()
            ));
            continue;
        }
        let popencode = proj.join(".opencode");
        let _ = fs::create_dir_all(&popencode);
        let pcfg = popencode.join("opencode.jsonc");
        if !pcfg.exists() {
            #[cfg(unix)]
            {
                if let Err(e) = std::os::unix::fs::symlink(&global_cfg, &pcfg) {
                    warn(&format!("couldn't link {}: {}", pcfg.display(), e));
                } else {
                    ok(&format!(
                        "linked {} → {}",
                        pcfg.display(),
                        global_cfg.display()
                    ));
                }
            }
            #[cfg(not(unix))]
            {
                let _ = (&global_cfg, &pcfg);
            }
        }
        if global_agents.is_dir() {
            let pagents = popencode.join("agents");
            let _ = fs::create_dir_all(&pagents);
            if let Ok(entries) = fs::read_dir(&global_agents) {
                let mut agent_files: Vec<PathBuf> = entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
                    .collect();
                agent_files.sort();
                for src in agent_files {
                    let Some(name) = src.file_name() else {
                        continue;
                    };
                    let dst = pagents.join(name);
                    if dst.exists() {
                        continue;
                    }
                    #[cfg(unix)]
                    {
                        if let Err(e) = std::os::unix::fs::symlink(&src, &dst) {
                            warn(&format!("couldn't link {}: {}", dst.display(), e));
                        } else {
                            ok(&format!("linked {} → {}", dst.display(), src.display()));
                        }
                    }
                }
            }
        }
    }
}

/// Serializes the swap of the panic hook in `run_part`.
static PART_HOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A part of a command: it reports its own problems with `warn`, and returns an error only when it
/// cannot go on.
type Part<'a> = Box<dyn FnOnce() -> Result<(), ConfigError> + 'a>;

/// A part that cannot fail: it only warns.
fn part<'a>(f: impl FnOnce() + 'a) -> Part<'a> {
    Box::new(move || {
        f();
        Ok(())
    })
}

/// Runs the parts of a command in order. One bad file must not stop the other parts: a failing part
/// is reported as `skipped a part: <why>` and counted. A panic is caught as a last safety net and
/// reported the same way. Returns how many parts failed.
fn run_parts(parts: Vec<Part<'_>>) -> usize {
    let _g = PART_HOOK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {})); // the warning below is the report, not a backtrace
    let mut failed = 0;
    for p in parts {
        let why = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(p)) {
            Ok(Ok(())) => continue,
            Ok(Err(e)) => e.to_string(),
            Err(p) => p
                .downcast_ref::<&str>()
                .map(ToString::to_string)
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown error".to_string()),
        };
        warn(&format!("skipped a part: {why}"));
        failed += 1;
    }
    std::panic::set_hook(prev);
    failed
}

/// The `cursor` command: runs each Cursor part. Returns 1 when a part failed, else 0.
pub fn cmd_cursor(args: &CursorArgs) -> i32 {
    let home = paths::home();
    header(&format!(
        "Cursor config from {} (profile: {})",
        tilde(&claude_dir()),
        args.profile
    ));
    let parts = vec![
        part(|| cursor_rules(&home, args.profile)),
        part(|| cursor_agents(&home)),
        part(|| cursor_hooks(&home)),
        part(|| cursor_mcp(&home)),
        part(|| cursor_superlite(&home)),
        part(|| link_skills(&home.join(".cursor").join("skills"))),
        Box::new(|| cursor_cli_config(&home)) as Part<'_>,
    ];
    i32::from(run_parts(parts) > 0)
}

/// Arguments of the `cursor` command.
#[derive(Parser, Debug)]
pub struct CursorArgs {
    /// owner pulls in the private owner.md rules
    #[arg(long, default_value_t = Profile::Shared, value_parser = str::parse::<Profile>)]
    pub profile: Profile,
    /// report what would change without writing
    #[arg(long)]
    pub dry_run: bool,
}

/// The profile of this machine (`owner` or `shared`), from the settings.
pub fn default_profile() -> Profile {
    presets::current_profile(&paths::home())
}

/// The command that copies stdin to the clipboard on this OS, or `None` when none is installed.
pub fn clipboard_command() -> Option<Vec<String>> {
    clipboard_command_in(env::var("PATH").ok().as_deref())
}

/// `clipboard_command` with the search path given, so a test does not change the process PATH.
pub fn clipboard_command_in(path: Option<&str>) -> Option<Vec<String>> {
    if cfg!(target_os = "macos") {
        return Some(vec!["pbcopy".to_string()]);
    }
    if cfg!(target_os = "windows") {
        return Some(vec!["clip".to_string()]);
    }
    linux_clipboard_in(path)
}

/// The first Linux clipboard tool found on `path`.
fn linux_clipboard_in(path: Option<&str>) -> Option<Vec<String>> {
    for cand in [
        vec!["wl-copy"],
        vec!["xclip", "-selection", "clipboard"],
        vec!["xsel", "--clipboard", "--input"],
    ] {
        if crate_which(cand[0], path) {
            return Some(cand.into_iter().map(String::from).collect());
        }
    }
    None
}
fn crate_which(cmd: &str, path: Option<&str>) -> bool {
    if let Some(path) = path {
        for dir in path.split(':') {
            let p = PathBuf::from(dir).join(cmd);
            if p.is_file() {
                return true;
            }
        }
    }
    false
}

/// The `user-rules` command: prints the Cursor User Rules text, or with `copy` puts it on the
/// clipboard and removes the file copies in `~/.cursor/rules`. Returns 1 when there is no clipboard tool.
pub fn cmd_user_rules(profile: Profile, copy: bool) -> i32 {
    let home = paths::home();
    let text = user_rules_text(&home, profile);
    if !copy {
        print!("{text}");
        return 0;
    }
    let Some(c) = clipboard_command() else {
        warn(
            "no clipboard tool found (install wl-clipboard or xclip). Printing the rules instead.",
        );
        print!("{text}");
        return 1;
    };
    let Ok(mut child) = process::Command::new(&c[0])
        .args(&c[1..])
        .stdin(process::Stdio::piped())
        .spawn()
    else {
        warn("no clipboard tool found. Printing the rules instead.");
        print!("{text}");
        return 1;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let _ = child.wait();
    write_or_warn(&home.join(USER_RULES_MARK), &(sha(&text) + "\n"), None);
    for f in ["claude-global.mdc", "claude-output-style.mdc"] {
        remove_generated(
            &home.join(".cursor").join("rules").join(f),
            "the rules move to Cursor User Rules",
        );
    }
    ok("copied the rules to the clipboard");
    info("Now: Cursor > Cursor Settings > Rules > User Rules > paste > save.");
    info(&format!(
        "To go back to the file copy: rm {} && agent-config cursor",
        tilde(&home.join(USER_RULES_MARK))
    ));
    0
}

/// The JSON as pretty text with a closing newline.
pub fn dump(obj: &Value) -> String {
    serde_json::to_string_pretty(obj).unwrap_or_default() + "\n"
}

// CLI args structs
/// The `agent-config` command line.
#[derive(Parser, Debug)]
#[command(
    name = "agent-config",
    about = "Build agent config for other harnesses from the ps plugin.",
    long_about = "Build agent config for other harnesses from the ps plugin.\n\n\
        cursor writes generated files under ~/.cursor (rules, agents) and merges keys\n\
        into the JSON files Cursor also writes itself. opencode writes generated files\n\
        under ~/.config/opencode and merges keys into opencode.jsonc and tui.json.\n\
        Neither writes under ~/.claude. presets sync copies the rules into ~/.claude/rules;\n\
        ports writes the Cursor plugin files in the checkout."
)]
pub struct Cli {
    /// Use this harness checkout (sets `PS_HARNESS_DIR`) instead of the installed plugin.
    #[arg(long, global = true)]
    pub repo: Option<PathBuf>,
    /// The command to run.
    #[command(subcommand)]
    pub cmd: Commands,
}

/// The `agent-config` subcommands.
#[derive(Subcommand, Debug)]
pub enum Commands {
    /// generate and merge Cursor config under ~/.cursor
    Cursor(CursorArgs),
    /// text for Cursor Settings > Rules > User Rules
    #[command(name = "user-rules")]
    UserRules(UserRulesArgs),
    /// generate and merge Opencode config under ~/.config/opencode
    Opencode(OpencodeArgs),
    /// copy the core rules and the enabled presets into ~/.claude/rules
    Presets(PresetsArgs),
    /// write the Cursor plugin files (rules/*.mdc, hooks/cursor-hooks.json) from the plugin sources
    Ports(PortsArgs),
}

/// Arguments of the `ports` command.
#[derive(Parser, Debug)]
pub struct PortsArgs {
    /// write nothing; exit 1 when a file is stale (for CI)
    #[arg(long)]
    pub check: bool,
}

/// Arguments of the `presets` command.
#[derive(Parser, Debug)]
pub struct PresetsArgs {
    /// sync: copy the core rules and the enabled presets into ~/.claude/rules
    #[arg(value_parser = ["sync"])]
    pub action: String,
    /// report what would change without writing
    #[arg(long)]
    pub dry_run: bool,
}

/// Arguments of the `user-rules` command.
#[derive(Parser, Debug)]
pub struct UserRulesArgs {
    /// owner pulls in the private ~/.config/dotfiles/owner.md rules
    #[arg(long, default_value_t = default_profile(), value_parser = str::parse::<Profile>)]
    pub profile: Profile,
    /// copy to the clipboard and drop the file copy
    #[arg(long)]
    pub copy: bool,
    /// report what would change without writing
    #[arg(long)]
    pub dry_run: bool,
}

/// Arguments of the `opencode` command.
#[derive(Parser, Debug)]
pub struct OpencodeArgs {
    /// owner pulls in the private ~/.config/dotfiles/owner.md rules
    #[arg(long, default_value_t = Profile::Shared, value_parser = str::parse::<Profile>)]
    pub profile: Profile,
    /// report what would change without writing
    #[arg(long)]
    pub dry_run: bool,
    /// comma/space-separated absolute project paths to mirror the global config into
    #[arg(long)]
    pub projects: Option<String>,
}

/// Runs the `agent-config` command line and returns the exit code.
pub fn run() -> i32 {
    run_cli(Cli::parse())
}

fn run_cli(cli: Cli) -> i32 {
    if let Some(r) = cli.repo {
        unsafe {
            env::set_var("PS_HARNESS_DIR", r);
        }
    }
    let (rc, label) = match cli.cmd {
        Commands::Cursor(a) => {
            set_dry(a.dry_run);
            (cmd_cursor_dispatch(&a), "Cursor config")
        }
        Commands::UserRules(a) => {
            set_dry(a.dry_run);
            (cmd_user_rules(a.profile, a.copy), "user-rules")
        }
        Commands::Opencode(a) => {
            set_dry(a.dry_run);
            (cmd_opencode_dispatch(&a), "Opencode config")
        }
        Commands::Presets(a) => {
            set_dry(a.dry_run);
            let home = paths::home();
            let on = presets::enabled(&home, presets::current_profile(&home));
            presets::sync(&claude_dir(), &home, &on);
            (0, "presets")
        }
        Commands::Ports(a) => (cmd_ports(a.check), "Cursor plugin files"),
    };
    summary(label);
    rc
}

fn cmd_cursor_dispatch(a: &CursorArgs) -> i32 {
    set_dry(a.dry_run);
    cmd_cursor(a)
}

fn cmd_opencode_dispatch(a: &OpencodeArgs) -> i32 {
    set_dry(a.dry_run);
    let home = paths::home();
    header(&format!(
        "Opencode config from {} (profile: {})",
        tilde(&claude_dir()),
        a.profile
    ));
    let projects = a
        .projects
        .as_ref()
        .filter(|s| !s.is_empty())
        .map(|s| s.split_whitespace().map(String::from).collect::<Vec<_>>());
    let parts = vec![
        part(|| opencode_agents(&home)),
        part(|| opencode_plugin(&home)),
        part(|| opencode_config(&home)),
        part(|| opencode_rules(&home, a.profile)),
        part(|| opencode_theme(&home)),
        part(|| link_skills(&home.join(".config").join("opencode").join("skills"))),
        part(|| opencode_projects(&home, projects)),
    ];
    i32::from(run_parts(parts) > 0)
}

/// Writes `~/.config/opencode/AGENTS.md`: the rules, enabled presets, owner overlay and reply style.
pub fn opencode_rules(home: &Path, profile: Profile) {
    let path = home.join(".config").join("opencode").join("AGENTS.md");
    if is_symlink(&path) || (path.exists() && !has_mark(&read_text(&path).unwrap_or_default())) {
        warn(&format!(
            "{} exists and is not ours ({} has no {} marker), left untouched. Move your own text into ~/.config/dotfiles/owner.md (dots settings) and it lands here too.",
            tilde(&path),
            tilde(&path),
            MARK
        ));
        return;
    }
    let overlay = owner_overlay(home, profile);
    let mut srcs: Vec<&str> = vec!["plugins/ps/core/rules.md"];
    if has_preset_rules(home, profile) {
        srcs.push("plugins/ps/presets");
    }
    let mut mode: Option<u32> = None;
    if overlay.is_some() {
        srcs.push("~/.config/dotfiles/owner.md");
        mode = Some(0o600);
    } else if profile == Profile::Owner {
        warn(
            "no ~/.config/dotfiles/owner.md, so the OpenCode rules have no owner-only rules. Add them with: dots settings",
        );
    }
    let stamp_line = stamp(&srcs);
    let mut text = format!(
        "{}{}{}",
        stamp_line,
        OPENCODE_NOTE,
        rules_text(home, profile)
    );
    if let Some((name, _, sbody)) = output_style(home) {
        text = format!(
            "{}\n\n# Reply style: {}\n\n{}",
            text.trim_end_matches('\n'),
            name,
            sbody
        );
    }
    write_generated(&path, &text, mode);
}

#[cfg(test)]
mod agent_config_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plugin_sh_is_a_full_path_on_windows_only() {
        let git = PathBuf::from(r"C:\Program Files\Git\usr\bin\sh.exe");
        assert_eq!(plugin_sh(true, Some(git.clone())), git.to_string_lossy());
        // a System32 path is never written, in any case or slash style; nothing found means `sh` by name
        assert_eq!(
            plugin_sh(true, Some(PathBuf::from(r"C:\Windows\System32\sh.exe"))),
            ""
        );
        assert_eq!(
            plugin_sh(true, Some(PathBuf::from("C:/WINDOWS/SYSTEM32/sh.exe"))),
            ""
        );
        assert_eq!(plugin_sh(true, None), "");
        // macOS and Linux keep `sh` by name
        assert_eq!(plugin_sh(false, Some(PathBuf::from("/bin/sh"))), "");
    }
    #[test]
    fn opencode_permission_keeps_the_effect() {
        let t = |cat: &str, pat: &str, eff: &str| {
            Some((cat.to_string(), pat.to_string(), eff.to_string()))
        };
        assert_eq!(
            opencode_permission("Read(./foo)", "deny"),
            t("read", "**/foo", "deny")
        );
        assert_eq!(
            opencode_permission("Bash(git status:*)", "allow"),
            t("bash", "git status *", "allow")
        );
        assert_eq!(
            opencode_permission("Bash(git push origin main)", "allow"),
            t("bash", "git push origin main", "allow")
        );
        // A deny stays a deny, for Bash too: it once came out as an allow.
        assert_eq!(
            opencode_permission("Bash(git push origin main)", "deny"),
            t("bash", "git push origin main", "deny")
        );
        assert_eq!(
            opencode_permission("Bash(rm:*)", "deny"),
            t("bash", "rm *", "deny")
        );
    }
}
