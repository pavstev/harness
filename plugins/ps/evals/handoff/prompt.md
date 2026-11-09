---
description: The user asks for a prompt for another session. The skill must save a brief to a file and reply with a short paste block that points at it. Known gap (2026-11-06) the eval sandbox denies the Write to ~/.claude/handoffs even with --allow-tools Write, so short-paste-block fails there; the skill then pastes the brief inline.
tags: [handoff]
runs: 1
max_turns: 15
allowed_tools: [Read, Glob, Grep, Skill]
---

Give me a prompt I can paste into a new Claude session so it can pick this up: the task is to upgrade our Next.js app from 14 to 15, the code lives in /srv/shop-web, tests run with `pnpm test`, and the hard part is that the old `getInitialProps` pages must move to the app router. Keep it short in the chat.
