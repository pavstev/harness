# Presets

Opt-in working habits. Each folder is one preset:

- `rules.md`: the rules. Front matter holds `name` (the folder name), `description` (one line) and
  `guard:` (the guard check ids the preset owns; the guard runs a check only while its preset is on).
At session start, `ensure` runs `agent-config presets sync`, which copies the core rules and each
enabled preset into `~/.claude/rules/` (`ps-core.md`, `preset-<name>.md`) with a marker line. A
file there without the marker is yours and stays. A preset that is off costs no tokens. The core
rules live in `plugins/ps/core/rules.md`.

| Preset | What it does | Guard |
|--------|--------------|-------|
| `workflow` | Speed over ceremony, hand-offs in files, helper briefs, question style and a fixed set of agents | G1-G7, G12, G13, G18, G19, G20, G22, H1, W5 |
| `models` | Effort and model picks for the main thread, helpers and hand-offs | G9, ROUTER |
| `clock` | Say the local time and an estimate with a range before and after each phase | G11 |
| `plain-writing` | Short plain sentences, no em dashes, no taglines | none |
| `no-ai-attribution` | Never add the assistant as co-author or add a "generated with" line | G17 |
| `ship-to-main` | Work lands on main in one commit and gets pushed in the repos of `SHIP_OWNERS`; the "archive this" routine | G10 |

The "What it does" column quotes each `rules.md` `description:`, which is the source. A new
install gets every preset on except `ship-to-main`. Change the list in the plugin settings
(`presets`), or with `PRESETS` in `dots settings` in the pavstev/dotfiles setup.

A preset holds rules only. Settings that go with a preset (a model, the output style, the
attribution switch) are not set by the plugin: Claude Code plugins cannot write the user's
`settings.json`. Set them yourself, or let the dotfiles settings builder do it.

## Add a preset

1. Make `plugins/ps/presets/<name>/rules.md`, at most 30 lines, with the three front matter keys.
2. Write it in neutral words: no city, plan name, weekday list or model version number; refer to
   other rules by name, never by number.
3. Add the name to `presets::ALL` in `crates/agent-config/src/presets.rs`.
4. Run `cargo test` in `crates/agent-config` (it also checks the Cursor rule files; refresh them
   with `agent-config ports`).
