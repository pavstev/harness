# AI agents

How Claude Code, Cursor and Opencode share one source, and what each one gets.

`plugins/ps/` is the source of truth. Claude Code loads it as a plugin. Cursor and Opencode get
it two ways: `agent-config` generates files for them, and it merges a few entries into config
files they also write.

Rules for generated files: a file with a `generated-by: ps-harness` marker is ours and is
rewritten (files with the older `generated-by: dotfiles` or `generated-by: agent-kit` marker count too). A file without it is
yours and is never touched. JSON files are merged key by key, your values win, and each change
leaves a `<file>.bak-<timestamp>` copy.

## Claude Code

`/plugin install ps@harness` loads the skills (`/ps:*`), agents (`ps:*`), output styles
(`ps:ELI5`, `ps:concise`) and hooks (`plugins/ps/hooks/hooks.json`) straight from the plugin.

At each session start the `ensure` hook:

- fetches the `agent-config` release binaries that match the plugin version into
  `~/.claude/plugins/data/ps-harness/bin` (in the background; hooks fail open until then),
- saves the plugin settings to `~/.claude/plugins/data/ps-harness/config`, for the status line
  and skill calls, which do not get them,
- runs `agent-config presets sync`, which copies the core rules and the enabled presets into
  `~/.claude/rules/` ([Presets](presets/README.md)).

The plugin never writes `~/.claude/settings.json`. Settings such as the model, the output style
or the status line are yours to set (the pavstev/dotfiles setup builds that file).

Settings the plugin reads, first match wins: the plugin option (`/plugin` > ps > configure), the
saved plugin `config`, then `~/.config/dotfiles/settings` when it exists. The names are
`PRESETS`, `TIMEZONE`, `SHIP_OWNERS`, `GUARD_OFF`,
`GUARD_SHADOW`, plus `THEME`, `CURSOR_MCP`, `OPENCODE_MCP` and `OPENCODE_PROJECTS` from the
dotfiles file.

## Cursor

Run `agent-config cursor` (the pavstev/dotfiles `dots` runs it for you).

- **Generated:** `~/.cursor/rules/claude-global.mdc` (the rules), `claude-output-style.mdc` (the
  active output style) and `~/.cursor/agents/*.md`.
- **Linked:** each skill folder into `~/.cursor/skills`.
- **Merged:** `~/.cursor/hooks.json` (the guard), `~/.cursor/mcp.json` (from
  `plugins/ps/cursor/mcp.json`; opt-in with `CURSOR_MCP`) and `~/.cursor/cli-config.json`
  (permissions from `~/.claude/settings.json`, attribution, status line). Commit attribution to
  the agent is always off.
- **Cloned:** [superlite](https://github.com/iha2/superlite) into `~/.cursor/plugins/local/superlite`
  when Claude Code has `superlite@superlite-dev` on in `~/.claude/settings.json`. Each run pulls
  it; off removes our clone. A real folder, because Cursor skips a link to a folder outside
  `plugins/local`.

Cursor can also install `ps` as a Cursor plugin from this repo (`.cursor-plugin/`):
`agent-config ports` makes its `rules/*.mdc` and `hooks/cursor-hooks.json`.

The full mapping and the gaps: [Cursor port](cursor-port.md).

## Opencode

Run `agent-config opencode` (the pavstev/dotfiles `dots` runs it for you).

- **Generated:** `~/.config/opencode/AGENTS.md` (the rules, the owner's private rules and the
  output style), `agents/*.md` (subagents), `themes/copper.json`, and the guard plugin
  `plugins/dots-guard.ts`.
- **Linked:** each skill folder into `~/.config/opencode/skills`.
- **Merged:** `opencode.jsonc` (`permission` from `~/.claude/settings.json`; `mcp` from
  `plugins/ps/cursor/mcp.json`, opt-in with `OPENCODE_MCP`) and `tui.json` (the theme name,
  unless it already names another theme). The superlite plugin spec goes into `plugins`
  (`plugin` when the file uses that V1 key) while Claude Code has `superlite@superlite-dev` on,
  and comes out when it is off.
- **Per project:** each path in `OPENCODE_PROJECTS` gets a `.opencode/` that links the global
  config and agents. What the project already has wins.

Opencode reads `AGENTS.md` as its global rules and falls back to `~/.claude/CLAUDE.md` only
when it is missing. That is why `AGENTS.md` is generated. The full mapping and the gaps:
[Opencode port](opencode-port.md).

## Where each guard check runs

One Rust library (`guard_checks`) holds the shared checks, so the three apps run the same code.
A check also needs its preset on, and `GUARD_OFF` turns one off in every app.

| Check | Claude Code | Cursor | Opencode |
|-------|-------------|--------|----------|
| G14 bare `sed -i` on macOS (a suffix such as `-i ''` or `-i.bak` passes) | deny | deny (`preToolUse`, shell) | deny (plugin) |
| G15 reading `local.zsh`, printing command lines | deny | deny (`preToolUse`: shell, read, grep) | deny (plugin) |
| G16 text with a private word or a secret leaving the machine | ask | ask (`beforeShellExecution`, `beforeMCPExecution`) | blocked, no ask |
| G17 assistant attribution in a commit, PR or issue (preset `no-ai-attribution`) | deny | deny (`preToolUse`, shell) | deny (plugin) |
| G21 `--no-verify`, or a push with `--force` | deny | deny (`preToolUse`, shell) | not tested |
| G3 context ceiling | yes | yes (`guard_cursor`, other modes) | no |
| H1 hint to use `rust-bin ctx` when Bash runs `sed -n` or `cat` on a code file, not a text or data file such as md, json or yaml (preset `workflow`; never a deny; at most 3 per session) | yes | no | not tested |
| W5 note "skip it" for a check command that already passed with the work tree unchanged (preset `workflow`; never a deny) | yes | no | not tested |
| Format on edit (`rust-bin --hook proj format`; not a guard check) | yes | no (Cursor has its own `afterFileEdit` hook) | no |
| G1, G2, G4 to G13, G18, G19, G20, G22, router | yes | no | not tested |

The Opencode plugin runs the whole `guard pretool` hook, so a Claude check that looks at a shell
command can also fire there. Only G14 to G17 are tested in Opencode.
