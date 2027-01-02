# Agent editor (no-code / low-code)

[All the pages about the interface](../web.md).

The **Editor** button of an agent (Settings › Agents) opens a **canvas of nodes**: the agent in the center, its settings on the left and its **sub-agents** on the right. A click on a node opens its form. On a phone, the canvas becomes a list of sections.

![Agent editor: canvas](../assets/screenshots/web/agent-builder-en.png)

- **Identity**: description and personality (`SOUL.md`). **Model**: the agent's default model.
- **Rights**: approval mode, network, package installation, host folders, allowed models. They replace the global ones in both directions, within the limits only the administrator sets: a folder is never writable where the global one is read-only, the daemon's network ceiling and the safety floor stay. Saving first shows the differences. **Widening** the rights is spelled out, requires a confirmation box, and is recorded in the audit log (`agent.rights.widen`).
- **Tools**: the groups of tools offered to the agent (`web`, `terminal`, `file`, `code_execution`, `skills`, `memory`, `clarify`, `delegation`). This can only **remove** tools, and only affects new conversations.
- **Skills**, **MCP servers** and their tools, **Memory**: what the agent uses among what the administrator allows.
- **Custom tools**: a call to a web API, described by a form: name, description, parameters, https address (`{{parameter}}` only after the host), method, headers (secrets are written `${NAME}`), JSON body. The model only gives the values of the parameters. **Each call asks for approval**, private addresses are refused, and the answer is marked as untrusted.
- **Sub-agents**: one form per specialist, which writes the [format of custom agents](../cli/customize.md#custom-agents).
- **Test**: a real conversation with the agent **as saved**. It acts for real and stays in the history.
- **Source**: the same files as they are; *Validate and compare* checks the text on the server and shows the differences before saving. *Coloured preview*, under the text, shows the file with the colours of its format.
- **Secrets**: a personality or a sub-agent holding what looks like a secret (a key, a token) is not saved; the message says which line, never the value. The same applies when an agent writes another agent's personality.

If someone else saved the same file of the Source view since you opened it, **Save** is refused and the difference between their text and yours is shown; saving again replaces theirs. The forms of the canvas are refused the same way: reload the page to see the other version.

![Agent editor: rights and widening](../assets/screenshots/web/agent-builder-rights-en.png)

![Agent editor: custom tool](../assets/screenshots/web/agent-builder-http-en.png)

![Agent editor: test panel](../assets/screenshots/web/agent-builder-test-en.png)

![Agent editor: source view](../assets/screenshots/web/agent-builder-source-en.png)

Reserved for administrators; each write is recorded in the audit log. API: `GET|PUT /api/profiles/{name}/builder`, `PUT /api/profiles/{name}/policy`, `PUT …/skills`, `PUT …/mcp`, `PUT …/http-tools`, `POST …/builder/validate`, `PUT|DELETE …/subagents/{agent}`.

## Test cases kept with the agent

In the **Source** view, `tests.yaml` holds the agent's test cases, in the format of [`neo eval`](../cli/eval.md). While it is empty, **Start with three examples** fills it with cases to adapt. It is saved with the agent and travels with its export. Run it with `neo eval <agent folder>/tests.yaml`; name the agent with `profile:` in the file.

## Exporting an agent

**Export**, at the top of the editor, downloads `<name>.neo-agent.tar`: readable text files with the personality, the description, the sub-agents, the skills, the avatar and, except for the `default` agent (whose configuration is the server's), its model, rights, MCP servers and HTTP tools. Never its memory, its conversations or a `.env`. A text that looks like a secret stops the export and names the file and the line. Two exports of an unchanged agent are identical, so that Git shows real differences. Administrators only (`GET /api/profiles/{name}/export`). **Examine a file…**, next to *Export* (`POST /api/agent-import/preview`), reads such an archive and shows whether the agent exists here, which files are new, different or only here (with the changed lines), what it needs, and which of its models and folders this server does not have. Examining writes nothing; an archive holding anything an export would not have written is refused. When the agent does not exist here, **Create this agent** (`POST /api/agent-import`) writes it with its personality, description, test cases and sub-agents; rights, skills and images are left out. When it exists, **Update this agent** writes those same files over its own, after saying which; the `default` agent is never updated. Its `neo-agent.json` lists what another server needs for it to work: the models, MCP servers, names of secrets (never a value) and host folders its YAML files name.

After `neo import-agent`, the models and folders the agent names that this server does not have are listed: it is installed all the same.

**In a pipeline.** `neo check-agent <folder>` checks an agent kept as a folder (an unpacked export, for instance in a Git repository) without any server: only the files of an agent, no text that looks like a secret, YAML that can be read, a format this version knows. It lists what the agent needs, and exits with 1 when it refuses the folder. Dot files are ignored.
