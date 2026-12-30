//! The opt-in presets under `plugins/ps/presets/`, the neutral core and neutral text in
//! `plugins/ps/`, and the rule copies of `presets sync`.

#![allow(clippy::unwrap_used, reason = "a test fails by panicking")]
mod common;

use common::{run_bin, temp_home, wr};
use std::fs;
use std::path::{Path, PathBuf};

const AC: &str = env!("CARGO_BIN_EXE_agent-config");

fn claude_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("plugins")
        .join("ps")
}

fn lines(p: &Path) -> usize {
    fs::read_to_string(p)
        .unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
        .lines()
        .count()
}

/// `(name, description, guard ids)` from the front matter of a rules file.
fn front_matter(p: &Path) -> (Option<String>, Option<String>, Option<Vec<String>>) {
    let text = fs::read_to_string(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
    let mut it = text.lines();
    assert_eq!(
        it.next(),
        Some("---"),
        "{} must start with front matter",
        p.display()
    );
    let (mut name, mut desc, mut guard) = (None, None, None);
    for l in it {
        if l == "---" {
            break;
        }
        if let Some(v) = l.strip_prefix("name:") {
            name = Some(v.trim().to_string());
        } else if let Some(v) = l.strip_prefix("description:") {
            desc = Some(v.trim().to_string());
        } else if let Some(v) = l.strip_prefix("guard:") {
            let inner = v.trim().trim_start_matches('[').trim_end_matches(']');
            guard = Some(
                inner
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
            );
        }
    }
    (name, desc, guard)
}

#[test]
fn presets_well_formed() {
    // which guard ids each preset owns is checked against the guard registry in src/bin/guard.rs
    let names = preset_names();
    assert!(names.contains(&"workflow".to_string()), "{names:?}");
    for name in &names {
        let rules = claude_dir().join("presets").join(name).join("rules.md");
        assert!(rules.is_file(), "{} missing", rules.display());
        let (n, d, g) = front_matter(&rules);
        assert_eq!(
            n.as_deref(),
            Some(name.as_str()),
            "{name}: name must equal the folder"
        );
        assert!(
            d.as_deref().is_some_and(|d| !d.is_empty()),
            "{name}: description is empty"
        );
        assert!(g.is_some(), "{name}: guard: line missing");
    }
}

/// The preset folders under plugins/ps/presets, sorted.
fn preset_names() -> Vec<String> {
    let dir = claude_dir().join("presets");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn core_is_short() {
    let c = claude_dir();
    let n = lines(&c.join("core").join("rules.md"));
    assert!(
        n <= 45,
        "plugins/ps/CLAUDE.md has {n} lines, the limit is 45"
    );
    for name in preset_names() {
        let p = c.join("presets").join(name).join("rules.md");
        let n = lines(&p);
        assert!(n <= 30, "{} has {n} lines, the limit is 30", p.display());
    }
}

/// Every text file under `claude/` (skips binaries and build output).
fn claude_text_files() -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for e in walkdir::WalkDir::new(claude_dir())
        .into_iter()
        .filter_map(Result::ok)
    {
        if !e.file_type().is_file() {
            continue;
        }
        if let Ok(text) = fs::read_to_string(e.path()) {
            out.push((e.path().to_path_buf(), text));
        }
    }
    assert!(out.len() > 20, "walked too few files under claude/");
    out
}

#[test]
fn no_personal_words() {
    let city: String = "anneiV".chars().rev().collect();
    let words = [city.as_str(), "Monday to Saturday", "Mon-Sat", "my brain"];
    let mut hits = Vec::new();
    for (p, text) in claude_text_files() {
        for (i, l) in text.lines().enumerate() {
            for w in words {
                if l.contains(w) {
                    hits.push(format!("{}:{}: {w}", p.display(), i + 1));
                }
            }
            // "the owner" alone is personal; "the owner profile" and "the owner overlay" name this repo's profile.
            let mut rest = l;
            while let Some(at) = rest.find("the owner") {
                let after = &rest[at + "the owner".len()..];
                if !(after.starts_with(" profile") || after.starts_with(" overlay")) {
                    hits.push(format!("{}:{}: the owner", p.display(), i + 1));
                }
                rest = after;
            }
        }
    }
    assert!(
        hits.is_empty(),
        "personal words in claude/:\n{}",
        hits.join("\n")
    );
}

// --- fixture: a fake plugin in a temp HOME -------------------------------------

struct Fx {
    tmp: PathBuf,
    home: PathBuf,
    repo: PathBuf,
}

impl Fx {
    fn new(tag: &str) -> Self {
        let tmp = temp_home(tag);
        let (home, repo) = (tmp.join("home"), tmp.join("repo"));
        fs::create_dir_all(&home).unwrap();
        Self { tmp, home, repo }
    }
    fn ac(&self, args: &[&str]) -> (i32, String, String) {
        let (home, repo) = (self.home.to_str().unwrap(), self.repo.to_str().unwrap());
        run_bin(
            AC,
            args,
            "",
            &[
                ("HOME", home),
                ("PS_HARNESS_DIR", repo),
                ("DOTFILES_VERBOSE", "1"),
            ],
            None,
        )
    }
    fn live(&self) -> PathBuf {
        self.home.join(".claude/settings.json")
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.tmp);
    }
}

// --- presets, settings, theme ---------------------------------------------------

use agent_config::presets;

/// A fake repo (core rules, two presets, the ELI5 output style) in a temp HOME. The live Claude
/// settings pick the plugin style by its full name, as Claude Code writes it.
fn px(tag: &str) -> Fx {
    let fx = Fx::new(tag);
    wr(&fx.live(), r#"{"outputStyle": "ps:ELI5"}"#);
    let c = fx.repo.join("plugins").join("ps");
    wr(&c.join("core").join("rules.md"), "# Core\n\ncore line\n");
    wr(
        &c.join("output-styles/ELI5.md"),
        "---\nname: ELI5\n---\nExplain it simply.\n",
    );
    wr(
        &c.join("presets/workflow/rules.md"),
        "---\nname: workflow\ndescription: d\nguard: [G1]\n---\n# Workflow\n\nworkflow line\n",
    );
    wr(
        &c.join("presets/plain-writing/rules.md"),
        "---\nname: plain-writing\ndescription: d\nguard: []\n---\n# Plain\n\nplain line\n",
    );
    fx
}

fn setting_file(fx: &Fx, text: &str) {
    wr(&fx.home.join(".config/dotfiles/settings"), text);
}

#[test]
fn shared_default_is_all_but_ship_to_main() {
    let home = temp_home("presets-default");
    let shared = presets::enabled_quiet(&home, "shared");
    assert_eq!(shared.len(), preset_names().len() - 1, "{shared:?}");
    assert!(!shared.iter().any(|n| n == "ship-to-main"));
    let owner = presets::enabled_quiet(&home, "owner");
    assert_eq!(owner.len(), preset_names().len());
    wr(
        &home.join(".config/dotfiles/settings"),
        "PRESETS=\"none\"\n",
    );
    assert_eq!(presets::enabled_quiet(&home, "owner"), [] as [String; 0]);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn unknown_preset_warns_and_skips() {
    let home = temp_home("presets-unknown");
    wr(
        &home.join(".config/dotfiles/settings"),
        "PRESETS=\"workflow nope\"\n",
    );
    assert_eq!(presets::enabled_quiet(&home, "shared"), ["workflow"]);
    // the warning shows in a real run
    let fx = px("presets-unknown-run");
    setting_file(&fx, "PRESETS=\"workflow nope\"\n");
    let (code, _, err) = fx.ac(&["opencode", "--profile", "shared"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("nope"), "{err}");
    let agents = fs::read_to_string(fx.home.join(".config/opencode/AGENTS.md")).unwrap();
    assert!(agents.contains("workflow line"));
    assert!(!agents.contains("plain line"));
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn opencode_rules_include_presets() {
    let fx = px("presets-opencode");
    wr(
        &fx.home.join(".config/dotfiles/owner.md"),
        "## Private\n\nowner line\n",
    );
    let (code, _, err) = fx.ac(&["opencode", "--profile", "owner"]);
    assert_eq!(code, 0, "{err}");
    let text = fs::read_to_string(fx.home.join(".config/opencode/AGENTS.md")).unwrap();
    let at = |s: &str| {
        text.find(s)
            .unwrap_or_else(|| panic!("{s} missing in\n{text}"))
    };
    assert!(at("core line") < at("workflow line"));
    assert!(at("plain line") < at("owner line"));
    assert!(at("owner line") < at("# Reply style: ELI5"));
}

#[test]
fn cursor_rule_includes_presets() {
    let fx = px("presets-cursor");
    let (code, _, err) = fx.ac(&["cursor", "--profile", "shared"]);
    assert_eq!(code, 0, "{err}");
    let text = fs::read_to_string(fx.home.join(".cursor/rules/claude-global.mdc")).unwrap();
    assert!(
        text.contains("core line") && text.contains("workflow line") && text.contains("plain line"),
        "{text}"
    );
    let (_, out, _) = fx.ac(&["user-rules", "--profile", "shared", "--dry-run"]);
    assert!(out.contains("workflow line"), "{out}");
}

#[test]
fn output_style_from_built_settings() {
    let fx = px("presets-style");
    setting_file(&fx, "PRESETS=\"workflow\"\n");
    // the repo base has no style; the built file does
    wr(&fx.live(), r#"{"outputStyle": "ELI5"}"#);
    assert_eq!(fx.ac(&["opencode", "--profile", "shared"]).0, 0);
    let text = fs::read_to_string(fx.home.join(".config/opencode/AGENTS.md")).unwrap();
    assert!(
        text.contains("# Reply style: ELI5") && text.contains("Explain it simply."),
        "{text}"
    );
    // and none when the built file says default
    wr(&fx.live(), r#"{"outputStyle": "default"}"#);
    assert_eq!(fx.ac(&["opencode", "--profile", "shared"]).0, 0);
    assert!(
        !fs::read_to_string(fx.home.join(".config/opencode/AGENTS.md"))
            .unwrap()
            .contains("Reply style")
    );
}

#[test]
fn theme_plain_skips_opencode_theme() {
    let fx = px("presets-theme");
    setting_file(&fx, "THEME=\"plain\"\n");
    let (code, out, err) = fx.ac(&["opencode", "--profile", "shared"]);
    assert_eq!(code, 0, "{err}");
    let dir = fx.home.join(".config/opencode");
    assert!(!dir.join("themes/copper.json").exists());
    assert!(!dir.join("tui.json").exists());
    assert!(
        !format!("{out}{err}").contains("uses your Opencode theme"),
        "{out}{err}"
    );
    // copper still writes it
    setting_file(&fx, "THEME=\"copper\"\n");
    fx.ac(&["opencode", "--profile", "shared"]);
    assert!(dir.join("themes/copper.json").is_file());
}

#[test]
fn profile_parses_and_prints() {
    use presets::Profile;
    assert_eq!("owner".parse::<Profile>().unwrap(), Profile::Owner);
    assert_eq!("shared".parse::<Profile>().unwrap(), Profile::Shared);
    assert!("root".parse::<Profile>().is_err() && "".parse::<Profile>().is_err());
    // callers that take a name read an unknown one as shared
    assert_eq!(Profile::from("root"), Profile::Shared);
    assert_eq!(Profile::Owner.to_string(), "owner");
    assert_eq!(Profile::default().to_string(), "shared");
}

#[test]
fn profile_read_only() {
    let home = temp_home("presets-profile");
    wr(&home.join(".config/dotfiles/owner.md"), "x\n");
    assert_eq!(presets::profile(&home), "owner");
    assert!(
        !home.join(".config/dotfiles/settings").exists(),
        "profile() must not write the settings file"
    );
    wr(
        &home.join(".config/dotfiles/settings"),
        "PROFILE=\"shared\"\n",
    );
    assert_eq!(presets::profile(&home), "shared");
    assert_eq!(
        fs::read_to_string(home.join(".config/dotfiles/settings")).unwrap(),
        "PROFILE=\"shared\"\n"
    );
    let _ = fs::remove_dir_all(&home);
}

fn first_line(p: &Path) -> String {
    fs::read_to_string(p)
        .unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn sync_copies_core_and_enabled_presets_with_the_mark() {
    let home = temp_home("presets-sync");
    let on = presets::enabled(&home, "shared");
    let wrote = presets::sync(&claude_dir(), &home, &on);
    assert_eq!(wrote, on.len() + 1, "core plus every enabled preset");
    let rules = home.join(".claude/rules");
    assert_eq!(first_line(&rules.join("ps-core.md")), presets::SYNC_MARK);
    let clock = fs::read_to_string(rules.join("preset-clock.md")).unwrap();
    assert!(clock.starts_with(presets::SYNC_MARK), "{clock}");
    assert!(
        !clock.contains("\n---\n"),
        "front matter is taken off: {clock}"
    );
    assert!(clock.contains("# Clock"), "{clock}");
    assert!(!rules.join("preset-ship-to-main.md").exists());
    assert_eq!(
        presets::sync(&claude_dir(), &home, &on),
        0,
        "a second run changes nothing"
    );
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn sync_leaves_links_and_files_that_are_not_its_own() {
    let home = temp_home("presets-sync-keep");
    let rules = home.join(".claude/rules");
    wr(&rules.join("preset-mine.md"), "mine\n");
    let target = home.join("elsewhere/clock/rules.md");
    wr(&target, "# old clock\n");
    std::os::unix::fs::symlink(&target, rules.join("preset-clock.md")).unwrap();
    let on = vec!["clock".to_string(), "workflow".to_string()];
    let wrote = presets::sync(&claude_dir(), &home, &on);
    assert_eq!(wrote, 2, "only the core and workflow are written");
    assert_eq!(
        fs::read_to_string(rules.join("preset-mine.md")).unwrap(),
        "mine\n"
    );
    assert_eq!(
        fs::read_link(rules.join("preset-clock.md")).unwrap(),
        target
    );
    assert_eq!(first_line(&rules.join("ps-core.md")), presets::SYNC_MARK);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn sync_rewrites_files_with_the_old_agent_kit_mark() {
    let home = temp_home("presets-sync-old-mark");
    let rules = home.join(".claude/rules");
    let old =
        "<!-- generated-by: agent-kit (ps plugin). Change the plugin settings, not this file. -->";
    wr(&rules.join("ps-core.md"), &format!("{old}\nold text\n"));
    presets::sync(&claude_dir(), &home, &[]);
    assert_eq!(first_line(&rules.join("ps-core.md")), presets::SYNC_MARK);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn sync_removes_its_copies_of_presets_that_are_off() {
    let home = temp_home("presets-sync-stale");
    let all: Vec<String> = presets::ALL.iter().map(ToString::to_string).collect();
    presets::sync(&claude_dir(), &home, &all);
    presets::sync(&claude_dir(), &home, &["clock".to_string()]);
    let mut left: Vec<String> = fs::read_dir(home.join(".claude/rules"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("preset-"))
        .collect();
    left.sort();
    assert_eq!(left, ["preset-clock.md"]);
    assert!(home.join(".claude/rules/ps-core.md").is_file());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn plugin_config_file_wins_over_the_dotfiles_settings() {
    let home = temp_home("presets-plugin-config");
    wr(
        &home.join(".config/dotfiles/settings"),
        "PRESETS=\"clock\"\n",
    );
    assert_eq!(agent_config::setting(&home, "PRESETS"), "clock");
    wr(
        &home.join(".claude/plugins/data/ps-harness/config"),
        "PRESETS=clock workflow\nTIMEZONE=\n",
    );
    assert_eq!(agent_config::setting(&home, "PRESETS"), "clock workflow");
    assert_eq!(
        presets::enabled_quiet(&home, "shared"),
        ["clock", "workflow"]
    );
    let _ = fs::remove_dir_all(&home);
}
