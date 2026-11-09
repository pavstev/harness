# Output styles

[Output styles](https://docs.claude.com/en/docs/claude-code/output-styles) change Claude Code's
system prompt and tone. Each `plugins/ps/output-styles/<name>.md` has YAML front matter (`name`,
`description`) and a body that says how to reply. The plugin ships them as `ps:<name>`, for
example `ps:ELI5`. Pick one with `/output-style` or set `"outputStyle"` in `settings.json`.

Only style files go in that folder: every Markdown file there loads as a style, so docs live here.

`agent-config cursor` and `agent-config opencode` copy the active style into the Cursor and
Opencode rules as a "Reply style" section.
