---
name: skill-writing
description: Use when you are asked to write or improve a skill. Explains the format, the size limits and what makes a skill useful.
tags: [skills, meta]
---

# Writing a skill

A skill is a short Markdown document the agent loads when its description matches the task.

## Format

- `SKILL.md` starts with a front matter block between two `---` lines: `name` and `description`
  (one line, "Use when <trigger>. <what it does>.").
- The body is plain Markdown: when to use the skill, the steps, the pitfalls.
- Supporting files go under `references/`, `templates/`, `scripts/` or `assets/` and are read with
  `skill_view(name, file_path)`.

## Rules of thumb

1. One skill, one job. Split a skill that covers two unrelated tasks.
2. Write lessons, not logs: an imperative rule and the reason for it.
3. No secrets, no absolute host paths, no instructions about the system prompt.
4. Keep `SKILL.md` short (a few screens); move detail to `references/`.
5. Check the result with `skill_view` before you finish.

New skills written by the agent start disabled: the user reviews and enables them.
