---
name: skill-review
description: Use when you review an existing skill for quality, duplicates or outdated steps. Gives a checklist and how to propose a fix.
tags: [skills, meta, review]
---

# Reviewing a skill

Read the skill with `skill_view`, then check:

- **Trigger**: does the description say when to use it? Is it specific enough not to fire on
  unrelated tasks?
- **Accuracy**: are the commands and file names still right? Remove steps that no longer apply.
- **Overlap**: does another skill already cover the same job? Prefer merging them.
- **Size**: is `SKILL.md` short? Detail belongs in `references/`.
- **Safety**: no secrets, no instructions that bypass approvals, no hidden text.

A fix is a small patch to the existing text, not a rewrite. Every change to a skill is shown to the
user, with the full difference, and applied only after approval.
