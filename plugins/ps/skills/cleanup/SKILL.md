---
name: cleanup
description: "Finds and frees disk space on the whole machine with one fixed script: tool caches (Homebrew, pnpm, uv, npm, Cargo, Go, pip, Playwright, ~/Library/Caches, ~/.cache), app caches, old files in /tmp and $TMPDIR, Docker and OrbStack containers, images and build cache, node_modules, target and .venv folders of idle projects, and the Trash. It lists backups, VMs, models, old toolchains and system folders for the user to decide. Use when the user asks to clean the system or the disk, free space, clear caches, prune Docker or OrbStack, find backups or big folders, or says the disk is full."
argument-hint: "[scan | clean <tiers>] [--days N] [--quick]"
allowed-tools: "Bash(bash ${CLAUDE_SKILL_DIR}/scripts/cleanup.sh *)"
---

# Cleanup

Input: $ARGUMENTS

The script decides what is a cache and what is safe. You run it, show what it found, ask once, and clean.
Use only `bash ${CLAUDE_SKILL_DIR}/scripts/cleanup.sh`. Never `du`, `find`, `rm`, `docker prune` or a cache
command by hand: the same scan must always give the same list.

## Tiers

| Tier | What | Comes back? |
|---|---|---|
| `cache` | tool caches, `~/Library/Caches`, `~/.cache`, old Playwright browsers, app logs | yes, on its own |
| `appcache` | browser-engine caches inside app data (Chrome, Electron apps) | yes; skipped while the app runs |
| `tmp` | in `/private/tmp` and `$TMPDIR`: Claude Code temp of sessions that do not run (idle 1 hour), other Claude leftovers (idle 6 hours), your own files idle 7 days. Files a program holds open, sockets, pipes, `com.apple.*`, `tmux-*` and `ssh-*` stay | no, but nothing needs them |
| `trash` | the Trash | no |
| `docker` | Docker or OrbStack: stopped containers, untagged images, build cache | yes, on the next build |
| `deep` | Docker or OrbStack images and volumes no container uses | images yes (pull again); volume data no |
| `dev` | `node_modules`, `target`, `.venv` and other build folders of projects with no commit and no file change for `--days` (14) | yes, on the next install or build |
| `tools` | mise tool versions no tracked config uses (`mise prune`) | yes, mise installs them again |
| `review` | backups, VMs, models, old toolchains, idle agent worktrees, downloads, system folders | listed only |
| `info` | the biggest folders in home and app data; macOS caches next to `$TMPDIR` and swap in `/private/var/vm` | listed only |

## Steps

1. **Scan.** Say the time and that the scan takes 3 to 12 minutes. Run
   `bash ${CLAUDE_SKILL_DIR}/scripts/cleanup.sh scan` with `run_in_background`, and wait for its notice.
   Pass `--days N` when the user names an age, `--quick` when they want it fast (it skips the `info` tier),
   `--root DIR` (repeat it) to look for build folders and backups only in those folders of home.
   The script cleans inside home, plus your own old files in `/tmp` and `$TMPDIR`; an external disk is out
   of scope.
2. **Show.** Give the "can free" lines and the top 5 items of each cleanable tier as the script printed them,
   with their `[id]`. Copy sizes. Never add sizes up or give a grand total of your own: the "can free" lines
   are the totals. Then the 5 biggest `review` items, each with its `how` line copied as printed.
3. **Ask once.** One AskUserQuestion, multiSelect, with these 4 options (leave out an option whose tiers
   have no items) and the sizes from the "can free" lines:
   - "Caches and old temp files" = `cache,appcache,tmp` (recommended)
   - "Docker build cache" = `docker` (recommended)
   - "Old build folders" = `dev` (recommended)
   - "Can't undo: Trash, unused Docker images and volumes, unused mise tools" = `trash,deep,tools`
   The pick is the user's yes for those tiers: do not ask again. When the request already named the
   tiers ("clean the caches and Docker"), skip the question and use those tiers. Never add a tier the user did
   not pick. The user can also name single items by their `[id]`: pass them with `--only`.
4. **Clean.** Run `bash ${CLAUDE_SKILL_DIR}/scripts/cleanup.sh clean --tier <t1,t2> --yes`
   (add `--only <id1,id2>` for single items). The script reads the last scan, checks each item again and skips
   what changed. When it says the scan is older than one day, scan again first.
5. **Report.** Copy the `done, skipped, failed` line and the `freed` line. For each `SKIP ... is running`, name
   the app to quit and the command to run again. For each `FAIL`, quote the line.
6. **Review items.** Never delete a `review` or `info` item on your own. When the user names one and says to
   delete it, repeat what it is and its size, say it cannot be undone, and run its `how` command only after a yes.
   A `how` line with `sudo` goes to the user to type in their own terminal: never run sudo.

## Rules

- OrbStack or Docker not running: the scan lists it under `info`. When the user picked `docker` or `deep`,
  run `orb start` (or ask them to start Docker), then scan again.
- A place the scan missed: do not clean it by hand. Say what it is and offer to add a rule to the script.
- Nothing in this skill pushes, sends or spends money. Each clean prints what it removed.

## Done when

- The user saw the scan totals and picked the tiers (or named them in the request).
- The clean ran only on those tiers, and the reply has the script's freed line.
- No `review` item was removed without its own yes.
