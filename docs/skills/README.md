# Skills

Custom [Claude Code Skills](https://code.claude.com/docs/en/skills) — reusable
instruction packages. Each skill is a folder with a `SKILL.md` (YAML frontmatter +
Markdown), optionally bundled with `scripts/` and reference files.

## How it's wired

The skills live in `plugins/ps/skills/<name>/`. Claude Code loads them from the plugin, so
`plugins/ps/skills/askme` is `/ps:askme`. `agent-config cursor` and `agent-config opencode` link
each skill folder into `~/.cursor/skills` and `~/.config/opencode/skills` (through the stable
`<plugin data>/plugin` link). They never touch skills they do not own.

## Rules every skill follows

The `skill_check` Rust bin enforces most of them. Run it from the repo root:

```sh
sh plugins/ps/bin/rust-bin skill_check            # all skills
sh plugins/ps/bin/rust-bin skill_check ps:askme   # one skill
cargo test --test runtime_bins                    # its own tests (in crates/agent-config)
```

`skill_check` names each failing rule: the `name` and folder match,
the description (third person, a quoted `: `, length), the body size, hardcoded skill paths, bad
links and junk files in the folder. What it does not check:

- `description` says what the skill does **and when** to use it. It never summarises the workflow:
  an agent that reads a summary skips the body.
- Long material goes in a sibling file linked from `SKILL.md`, one level deep, so the body stays
  under ~5k tokens.
- Bundled scripts run through an interpreter via `${CLAUDE_SKILL_DIR}`. Pre-approve them with
  `allowed-tools: Bash(${CLAUDE_SKILL_DIR}/scripts/*)`. `allowed-tools` only skips prompts; it
  does not fence the agent in.

## Add your own

```sh
cp -r docs/skills/_template plugins/ps/skills/my-skill
$EDITOR plugins/ps/skills/my-skill/SKILL.md   # set name + description, keep the body short
sh plugins/ps/bin/rust-bin skill_check ps:my-skill
```

Bump the plugin version and release it (see `AGENTS.md`) so installed copies get the skill.

Test it with fresh subagents: run one on a realistic task without the change,
then one with it. Fix what the first run got wrong.

## A `verify` skill in a project

Claude Code 2.1.286 and later tells Claude to run a skill named `verify` right before each
commit, except for docs-only and test-only changes ([docs](https://code.claude.com/docs/en/skills),
"Run your checks before each commit"). Three things must hold when the session starts: the skill is
a user, project, enterprise or additional-directory skill (or a `.claude/commands/verify.md`), Claude
may invoke it (no `disable-model-invocation: true`), and `includeGitInstructions` is not off. Plugin
skills and the bundled `/verify` do not count.

A project adds it as `.claude/skills/verify/SKILL.md`. Copy the project's fast check from
`rust-bin proj detect` (`check_fast`):

```markdown
---
name: verify
description: "Runs the fast check before a commit. Use before every commit that changes code."
allowed-tools: "Bash(pnpm run check:fast)"
---

Run `pnpm run check:fast` once. If it fails, fix the cause and run it again. Do not commit on a failure.
```

Replace the command with the project's own `check_fast`.

## Provenance

See [`SOURCES.md`](SOURCES.md) for where the ideas behind each skill came from.
