# Writing documentation

## Two audiences, two places

| Audience | Where | What it contains |
|---|---|---|
| **Using** neo: installing it, configuring it, using it, troubleshooting it | `README.md`, `docs/*.md`, `docs/installation/`, `docs/administration/` | steps and settings |
| **Contributing**, humans and agents | `CONTRIBUTING.md`, `CLAUDE.md`, `docs/contributing/` | architecture, contracts, security, checks |

## Two languages

English is the reference, French is alongside. A page has the same name in both: `docs/web.md` and `docs/fr/web.md`. At the root, the French version is called `README.fr.md`, `CONTRIBUTING.fr.md`…

A change updates **both** versions in the same pull request. The check fails if a page exists in one language only, except for the contracts, the threat models, the design notes and the architecture decisions, which stay in `docs/fr/contributing/`.

## Layout

```text
docs/
├── README.md               index: where to go depending on the need
├── installation/           one page per installation mode
├── administration/         configuring and checking a Linux server
├── web.md  cli.md  config.md  …   one page per subject
├── contributing/           architecture, checks, documentation
├── examples/               files to copy
├── assets/  brand/         images, generated screenshots, logo
└── fr/                     the same pages in French, and:
    └── contributing/
        ├── adr/            architecture decisions
        ├── contract/       methods, routes, recorded exchanges
        ├── notes/          design notes
        └── security/       threat models
```

The [site](../../site/README.md) is built from these same files: there is nothing else to write.

## Rules

1. **No internal marker.** A milestone, batch or phase number means nothing to the reader. Write what the thing does. A file name says its subject.
2. **A fact lives in a single place.** Elsewhere, a link.
3. **Check before writing.** A command, a key or a default value comes from the code or a script, not from memory.
4. **Say what is missing.** If a mode does not offer a step, or if something has not been tried, write it.
5. **Short sentences.** A technical term is explained the first time it appears. A procedure is a numbered list.
6. **No personal data or secret.** `alice@example.com`, `you@example.com`, made-up keys.

### An installation page

They all follow the same outline: *Who it is for*, *Requirements*, *Steps*, *Checking that it works*, *Updating*, *Uninstalling or going back*, *What next*. A new page is added to the table of [`installation/README.md`](../installation/README.md).

### Screenshots

They are generated, never edited: [`scripts/screenshots/README.md`](../../scripts/screenshots/README.md).

## Checking

```bash
node scripts/check-doc-links.mjs                 # links, anchors, translations, markers
node scripts/screenshots/capture.mjs --check     # screenshots
```

Both run without dependencies, in `scripts/ci-local.sh` and in CI. The first one fails if an internal link leads nowhere, if an anchor does not exist, if a page has no translation, or if an internal marker comes back.

## Renaming a page

1. `git mv` in both languages, to keep the history.
2. `git grep` the old name **in the whole repository**: code, scripts, `.github/`, `deploy/` and error messages quote the documentation.
3. Update the [index](../README.md), then run the check.
