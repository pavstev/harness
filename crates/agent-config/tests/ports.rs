//! The Cursor plugin files (`agent-config ports`) and the skill links for Cursor and Opencode.

#![allow(clippy::unwrap_used, reason = "a test fails by panicking")]
mod common;

use common::{temp_home, wr};
use std::fs;
use std::path::{Path, PathBuf};

fn plugin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("plugins")
        .join("ps")
}

#[test]
fn port_files_cover_core_every_preset_and_the_hooks() {
    let files = agent_config::port_files(&plugin());
    let names: Vec<String> = files.iter().map(|(p, _)| p.display().to_string()).collect();
    assert_eq!(
        names.len(),
        agent_config::presets::ALL.len() + 2,
        "{names:?}"
    );
    assert!(names.contains(&"rules/ps-core.mdc".to_string()));
    for (path, text) in &files {
        if path.extension().is_some_and(|x| x == "mdc") {
            assert!(text.starts_with("---\ndescription: "), "{}", path.display());
            assert!(
                text.contains("\nalwaysApply: true\n---\n"),
                "{}",
                path.display()
            );
        }
    }
    let (_, hooks) = files.last().unwrap();
    let v: serde_json::Value = serde_json::from_str(hooks).unwrap();
    let all: Vec<&str> = v["hooks"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|l| l.as_array().unwrap())
        .map(|e| e["command"].as_str().unwrap())
        .collect();
    assert_eq!(all.len(), 9);
    assert!(
        all.iter().all(
            |c| c.starts_with("sh \"${CURSOR_PLUGIN_ROOT}/bin/rust-bin\" --hook guard_cursor ")
        ),
        "{all:?}"
    );
}

#[test]
fn committed_port_files_are_fresh() {
    let plugin = plugin();
    for (rel, text) in agent_config::port_files(&plugin) {
        let have = fs::read_to_string(plugin.join(&rel)).unwrap_or_default();
        assert_eq!(
            have,
            text,
            "{} is stale: run agent-config ports",
            rel.display()
        );
    }
}

#[test]
fn link_skills_links_ours_keeps_others_and_drops_gone_ones() {
    let home = temp_home("ports-skills");
    let dest = home.join("skills");
    let src = agent_config::stable_plugin_dir().join("skills");
    wr(&dest.join("mine").join("SKILL.md"), "mine\n");
    fs::create_dir_all(&dest).unwrap();
    std::os::unix::fs::symlink(src.join("gone"), dest.join("gone")).unwrap();
    // links from the time the plugin was called ps@agent-kit: one skill still there, one gone
    let old = home.join(".claude/plugins/data/ps-agent-kit/plugin/skills");
    std::os::unix::fs::symlink(old.join("askme"), dest.join("askme")).unwrap();
    std::os::unix::fs::symlink(old.join("old-gone"), dest.join("old-gone")).unwrap();
    agent_config::link_skills(&dest);
    assert_eq!(
        fs::read_link(dest.join("askme")).unwrap(),
        src.join("askme")
    );
    assert!(
        dest.join("mine").join("SKILL.md").is_file(),
        "not ours: kept"
    );
    assert!(
        !agent_config::is_symlink(&dest.join("gone")),
        "stale link removed"
    );
    assert!(
        !agent_config::is_symlink(&dest.join("old-gone")),
        "stale link of the old plugin name removed"
    );
    let _ = fs::remove_dir_all(&home);
}
