# MCP servers in the interface

Adding, authorizing and limiting them, in *Settings › MCP*. [All the pages about the interface](../web.md).

**Adding one.** From the **catalog** of known remote connectors (Gmail, Google Calendar and Drive, Slack, Notion, Linear, Atlassian, GitHub, Sentry, Stripe…), from the **official registry**, or by hand. A connector with a token refers to `${GITHUB_TOKEN}` (or another variable): define its value among the secrets.

![Settings: catalog of MCP connectors](../assets/screenshots/web/settings-mcp-catalog-en.png)

**The official registry** ([registry.modelcontextprotocol.io](https://registry.modelcontextprotocol.io)) is published by third parties and not verified. neo only keeps what is safe: remote servers in https; the entry is read again from the registry by its name at installation; a secret header becomes a reference to a variable; the approval of the tools is on. `NEO_MCP_REGISTRY_URL` replaces its address (an internal mirror); empty, the registry is off.

![Settings: official registry of MCP servers](../assets/screenshots/web/settings-mcp-registry-en.png)

![Settings: adding an MCP server](../assets/screenshots/web/settings-mcp-add-en.png)

**Authorizing one (OAuth).** The **Authorize** button opens the provider's page in a tab; once connected, it becomes **Disconnect**. It requires neo's public address, in https: as long as it is missing, an **OAuth return address** box asks the administrator for it, and shows the return address to declare at the provider. Gmail and Google Workspace require a client created in your own Google Cloud project: the **OAuth client** panel under the server ([details](../config/mcp.md#a-servers-oauth-client-mcp_serversnameoauth)).

![Settings: an MCP server waiting for authorization](../assets/screenshots/web/settings-mcp-oauth-en.png)

![Settings: OAuth return address](../assets/screenshots/web/settings-mcp-oauth-address-en.png)

![Settings: an MCP server's OAuth client](../assets/screenshots/web/settings-mcp-oauth-client-en.png)

**Tools.** Under each server, one switch per tool (the list comes from the latest **Test**); a tool turned off is offered to no agent. Each agent can narrow its own list, never widen it: [the three levels](../config/mcp.md#mcp-tools-per-tool-and-per-agent).

![Settings: MCP tools, one switch per tool](../assets/screenshots/web/settings-mcp-tools-en.png)

Next to each tool, its approval: the server's rule, a card at each call, or never a card. **Effective grants** sums up what the server may do and the key that decides it: [rights of MCP servers and tools](../administration/mcp-permissions.md).

![Settings: the grants of an MCP server](../assets/screenshots/web/settings-mcp-grants-en.png)

![Settings: agents with their MCP servers and tools](../assets/screenshots/web/settings-agents-mcp-en.png)

**An agent does not see a server's tools?** They are frozen in a conversation when it is **created**, from the latest test. A server that gives none says so in red: *never tested*, *configuration changed since the test*, *server down*, or *tools too heavy for the budget* (`mcp.max_schema_bytes_per_session`).

**npm servers.** **Add an npm server** runs `npx -y <package>@x.y.z` in the MCP daemon, with an exact version, an approval per call and an **Update** button. It needs Node.js on the daemon's machine. The package goes in `mcp.npm_packages`. draw.io's official server is in the catalog in two modes: **Local (npm)**, or **Remote (https)**, without installation but with your diagrams sent to `mcp.draw.io`. The choice of version is an act of trust in the package's publisher; its own dependencies are not pinned.

![Settings: MCP, recommended catalog: draw.io (remote or local mode), Excalidraw and Mermaid](../assets/screenshots/web/settings-mcp-drawio-en.png)

![Settings: MCP limits and security](../assets/screenshots/web/settings-mcp-limits-en.png)
