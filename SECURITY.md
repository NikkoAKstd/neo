# Security

English · [Français](SECURITY.fr.md)

## Reporting a vulnerability

**Do not open a public issue.** Use GitHub's private form: the repository's **Security** tab, then **Report a vulnerability**.

Please include:

- the version (`neo version`) and the installation mode;
- what an attacker can do, and what they need first (an account, a page the agent reads, access to the machine…);
- the steps to reproduce it, with made-up data and keys.

Never send a real key, token or conversation.

## Supported versions

Only the latest published version receives fixes. `neo update` installs it.

## What counts as a vulnerability

neo runs commands chosen by a language model. That model can be wrong, or be influenced by what it reads. The protections do not rely on its good behavior. So these are vulnerabilities:

- an action that should ask for approval and runs without it;
- a command run by the agent that reads neo's keys, its database or another profile's data;
- a person who gets in without being authorized, or reads someone else's conversation;
- a secret written in a log, an export or a shared conversation.

An agent that gives a bad answer, or an action you approved yourself, is not one.

## How neo protects itself

- [Isolated tools](docs/administration/isolated-tools.md) and [how to check them](docs/administration/verify-isolation.md) on your own server
- [Threat models](docs/fr/contributing/security/README.md), by topic: what is protected, how, and which risks are accepted (in French)
