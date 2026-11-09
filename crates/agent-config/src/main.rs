//! The `agent-config` command: builds the Cursor and Opencode config from the ps plugin, copies
//! the plugin rules into `~/.claude/rules` and writes the Cursor plugin files. The work is in the
//! library.
fn main() {
    std::process::exit(agent_config::run());
}
