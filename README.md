# tackroom

A tack room is where a horse's harness is kept. This repo keeps an AI coding harness: one
plugin, `ps`, with skills, agents, rules (presets), guard hooks and a status line. It works in
Claude Code, Cursor and Opencode.

What you get:

- **Skills** (`/ps:askme`, `/ps:autopilot`, `/ps:handoff`, `/ps:review-panel` and more): fixed
  steps for jobs that come back often.
- **Agents** (`ps:worker`, `ps:researcher`, `ps:code-reviewer` and more): small helpers with only
  the tools their job needs.
- **Presets**: opt-in rule sets, for example plain writing, a clock, no AI attribution in commits.
- **Guard hooks**: a Rust binary that checks each tool call and blocks known bad moves, such as
  a secret in a command.

Shell, terminal and editor config live in a separate repo:
[pavstev/dotfiles](https://github.com/pavstev/dotfiles). The plugin works without it.

## Install

Claude Code:

```
/plugin marketplace add pavstev/tackroom
/plugin install ps@tackroom
```

Then set your values in `/plugin` > `ps` > configure (presets, time zone, ship-to-main owners,
guard checks). The first session downloads the `agent-config` binaries that match the plugin
version from the GitHub release into `~/.claude/plugins/data/ps-tackroom/bin`, in the
background. No Rust toolchain is needed. Until they are there, the hooks do nothing.

How the download works:

- `curl` fetches the release asset and `SHA256SUMS`, and the sum is checked.
- For a private fork, `curl` gets a 404, so it falls back to `gh release download` with your
  GitHub CLI login (`gh auth login` once). Point it at your fork with `TACKROOM_REPO=owner/name`.

Cursor and Opencode use the binaries and the plugin copy that Claude Code keeps in
`~/.claude/plugins/data/ps-tackroom/`. After the first Claude Code session, run once:

```
~/.claude/plugins/data/ps-tackroom/bin/rust-bin agent-config cursor
~/.claude/plugins/data/ps-tackroom/bin/rust-bin agent-config opencode
```

They write the rules, agents and guard hooks, and link the skills into `~/.cursor/skills/` and
`~/.config/opencode/skills/`. The links go through `.../ps-tackroom/plugin`, which points at the
current plugin version, so they survive updates. Cursor can also install `ps` as a Cursor plugin
from this repo (`.cursor-plugin/`). Details: [docs/ai-agents.md](docs/ai-agents.md).

## What is inside

| Path | Holds |
|---|---|
| `plugins/ps/skills/` | the `/ps:*` skills |
| `plugins/ps/agents/` | the shared agents (researcher, worker, reviewers) |
| `plugins/ps/presets/` | opt-in rule sets, copied to `~/.claude/rules/` at session start |
| `plugins/ps/core/` | the global rules, copied to `~/.claude/rules/ps-core.md` |
| `plugins/ps/hooks/` | the guard and router hooks (`cursor-hooks.json` is made) |
| `plugins/ps/rules/` | Cursor rules, made by `agent-config ports` |
| `plugins/ps/bin/` | `rust-bin` (runs a binary) and `ensure` (fetches them, syncs rules) |
| `plugins/ps/output-styles/` | output styles (`ps:ELI5`, `ps:concise`) |
| `crates/agent-config/` | the Rust code behind the hooks and skills |
| `docs/` | how the guard, skills, presets and ports work |

## Develop

Checks, all in `crates/agent-config` unless noted:

```
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
claude plugin validate --strict plugins/ps     # from the repo root
```

`cargo test` also fails when the Cursor files in `plugins/ps/rules/` and
`plugins/ps/hooks/cursor-hooks.json` are stale. Refresh them from the repo root with
`TACKROOM_DIR=$PWD crates/agent-config/target/debug/agent-config ports`. See `AGENTS.md` for the
rules and the release steps.

## License

MIT, see [LICENSE](LICENSE).
