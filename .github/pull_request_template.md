<!--
Target branch: develop.
Title: type(scope): description. It becomes the commit, the release note and the next version number:
  feat → minor · fix, perf, refactor, security, build → patch · add ! for a breaking change → major
  docs, test, ci, chore, style → no new version
-->

## What changes

<!-- For the person who uses neo: what they can do now, or what no longer goes wrong. -->

## Why

<!-- The need, or the bug. "Closes #123" closes the issue when this is merged into develop. If this only does part
     of it, write "Part of #123": the issue stays open. -->

## How it was checked

<!-- Commands run and their result, what you tried by hand, and what you could not check. -->

## Checklist

- [ ] `scripts/ci-local.sh` passes
- [ ] Tests cover the change
- [ ] Documentation updated in English **and** French (`docs/`, `docs/fr/`)
- [ ] Interface changed: screenshots regenerated, with `manifest.json`
- [ ] No secret, no personal data
- [ ] Breaking change: `!` in the title, and what to do to upgrade is written above
