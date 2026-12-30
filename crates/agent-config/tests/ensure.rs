//! The `ensure` hook (`plugins/ps/bin/ensure`): the link `~/.claude/hooks`, in a temp HOME and
//! without a download.
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "a test fails by panicking")]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

const OLD: &str = ".claude/plugins/data/ps-agent-kit/bin";

fn plugin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/ps")
}

/// Run the hook with a temp HOME that has no plugin binaries.
fn ensure(home: &Path, data: Option<&str>) {
    let mut cmd = Command::new("sh");
    if let Some(d) = data {
        cmd.env("CLAUDE_PLUGIN_DATA", home.join(d));
    } else {
        cmd.env_remove("CLAUDE_PLUGIN_DATA");
    }
    let st = cmd
        .arg(plugin().join("bin/ensure"))
        .env("HOME", home)
        .env("CLAUDE_PLUGIN_ROOT", plugin())
        .env("PS_HARNESS_NO_FETCH", "1")
        .env_remove("PS_HARNESS_BIN_DIR")
        .status()
        .unwrap();
    assert!(st.success());
}

fn hooks_after(old: Option<&str>, data: Option<&str>) -> (PathBuf, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let claude = t.path().join(".claude");
    fs::create_dir_all(&claude).unwrap();
    if let Some(target) = old {
        symlink(t.path().join(target), claude.join("hooks")).unwrap();
    }
    ensure(t.path(), data);
    (
        fs::read_link(claude.join("hooks")).unwrap(),
        t.path().to_path_buf(),
    )
}

#[test]
fn the_hooks_link_is_made_when_missing() {
    let (link, home) = hooks_after(None, None);
    assert_eq!(link, home.join(".claude/plugins/data/ps-harness/bin"));
}

#[test]
fn the_link_of_the_old_plugin_name_moves() {
    let (link, home) = hooks_after(Some(OLD), None);
    assert_eq!(link, home.join(".claude/plugins/data/ps-harness/bin"));
}

#[test]
fn a_link_that_is_not_ours_stays() {
    let (link, home) = hooks_after(Some("my-hooks"), None);
    assert_eq!(link, home.join("my-hooks"));
}

/// `claude --plugin-dir` gives the plugin a throwaway data folder with no binaries.
#[test]
fn a_plugin_dir_run_leaves_the_link() {
    let (link, home) = hooks_after(Some(OLD), Some(".claude/plugins/data/ps-inline"));
    assert_eq!(link, home.join(OLD));
}
