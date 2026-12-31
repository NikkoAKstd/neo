# Contributing: the technical documentation

For whoever changes neo, human or agent. To **use** neo, see the [user documentation](../README.md).

## Where to start

1. [`CONTRIBUTING.md`](../../CONTRIBUTING.md): cloning, building, testing, proposing a change.
2. [`CLAUDE.md`](../../CLAUDE.md): the instructions that agents follow (screenshots, disk space, code graph).
3. [Architecture](architecture.md): the components, their boundaries, the path of a message.

## Depending on what you change

| You change… | Read | Update |
|---|---|---|
| the server's or the core's code | [architecture](architecture.md) | the crate's tests |
| a method, a route or an event | [contract](../fr/contributing/contract/README.md), [recorded contract](../fr/contributing/contract/tier1.md), [profiles](../fr/contributing/contract/bot-profiles.md) | the contract |
| the tools, the network, the secrets, the rights | the subject's [threat model](../fr/contributing/security/README.md) | that model, and `scripts/verify-isolation.sh` if a criterion changes |
| the web interface or the CLI's output | [`DESIGN.md`](../../DESIGN.md), [`PRODUCT.md`](../../PRODUCT.md), [web](../web/extending.md#developing-the-interface) | the [screenshots](../../scripts/screenshots/README.md) |
| a configuration key | [`config.md`](../config.md) | the page of its section, under `config/`, and [`config.example.yaml`](../examples/config.example.yaml) |
| the documentation | [conventions](documentation.md) | the [index](../README.md) if a page is added |
| a mechanism that spans several crates | [design notes](../fr/contributing/notes/README.md) | the note |
| a decision that commits the future | [architecture decisions](../fr/contributing/adr/README.md) | a new decision |

The contract, the threat models, the design notes and the architecture decisions only exist in French for now. A translation is welcome.

## Adding a text

- **On a screen**: write it in French in `tr("…")` and add its English to `web/src/lib/i18n.en.ts` (a test refuses a missing one).
- **Sent by the server** (feed, error, report, webhook, log): write it in English. To show it in the person's language, the screen rebuilds it from the event and its values (`feedTitle` in `web/src/lib/settings.ts`) or translates it in `web/src/lib/serverText.ts`. A test refuses a sentence in French in the server's sources.
- **In Slack or Teams**: both languages at once, `t(config, english, french)` (`chat.language`).

## Checking and publishing

- [Checks and releases](ci-cd.md): `scripts/ci-local.sh`, workflows, publishing.
- [Trials in real conditions](real-conditions.md): what each published version goes through, and the checks by hand.
- [Tests with Slack, Teams and API programs](connector-tests.md): what is imitated, what runs against the real services, and the test accounts to prepare.
- [Manual checks of the CLI](../fr/contributing/cli-checks.md): what the tests do not cover (in French).
- [Local SSO test bench](../../deploy/local-sso/README.md): trying the company sign-in on your machine.
