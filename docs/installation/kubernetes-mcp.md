# Kubernetes: stdio MCP servers

[Kubernetes options](kubernetes-options.md).

**HTTP** MCP servers (`url:` in `mcp_servers`) work without anything more: the server calls them itself. A **stdio** server is a local program that the MCP daemon (`neo-toolrunner --mcp`) starts and watches. `mcp.enabled: true` adds this daemon to the pod, **with or without** the tools:

1. set `mcp: {enabled: true}` in `values.yaml`, allow privileged pods in the namespace, and apply (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`);
2. declare your servers in `mcp_servers:` of `config.yaml` (and, if the first start is behind you, the block `mcp: {enabled: true, socket: /run/neo-mcp/mcp.sock, allow_launchers: true}`);
3. a server's secrets are referenced as `${NAME}` and provided like the model keys: a `NAME` key in the `neo-llm` Secret.

```
 neo container (uid 10001)                       mcp container (uid 10003, no capability at all)
 resolves ${NAME}, asks for the starts    ───▶     neo-toolrunner --mcp: one sub-cgroup per server
                                  /run/neo-mcp/mcp.sock                 the MCP servers (stdio)
 initContainer net-guard (NET_ADMIN, once): firewall rules of the pod aimed at uid 10003
```

The MCP daemon is a **separate** container from the tools, under another uid: its memory holds the secrets of each started server, and the agent's commands must not be able to read it.

Its guarantees are those of the VPS, rebuilt as for the tools (peer uid check on the socket, delegated cgroup then dropped capabilities), plus one thing the systemd unit did with `IPAddressDeny=`: **the network guard**.

MCP servers need the Internet (their APIs), but share the pod's network with the server, which trusts the identity its neighboring proxy gives it: without a guard, an MCP server could reach `127.0.0.1:9119` and pass for any user, or reach the cluster's API, the other services and the provider's metadata.

The `net-guard` initContainer therefore sets `iptables` rules once on uid 10003: loopback, `0.0.0.0`, private networks (10/8, 172.16/12, 192.168/16, CGNAT, link-local including `169.254.169.254`) and their IPv6 equivalents are refused; the Internet and the pod's DNS resolvers stay open. If the rules cannot be set (kernel without `iptables`, `NET_ADMIN` refused), **the pod stays in `Init`**: never an MCP server without a guard.

This is not egress filtering by destination: to allow only certain hosts, add an egress `NetworkPolicy`.

**The servers' commands.** The image ships `node`, `npm`, `npx`, `uv`, `uvx` and `python3` (versions: build arguments `NODE_VERSION` and `UV_VERSION`), and the chart starts the daemon with `--allow-launchers`: a server is declared as is, for example `command: npx` + `args: ["-y", "@modelcontextprotocol/server-everything"]`, or `command: uvx` + `args: ["mcp-server-fetch"]`.

Each server writes to its own folder only, as on a VPS: [isolation between servers](../administration/mcp-servers.md#8-isolation-between-servers), by the kernel of the node.

Add `allow_launchers: true` to the `mcp:` block of `config.yaml` (the server enforces the rule too). These launchers download the package at each start of the pod (caches in a 512 Mi `emptyDir`): the daemon only needs outbound access to the registry, and a server whose version you want to pin is written `package@1.2.3`.

A server that needs something else (Go, Java…) calls for a derived image (`FROM` yours).

**Same requirements as the tools**: a `privileged` namespace (set by you), nodes on cgroup v2; and also a kernel that provides `iptables` (nf_tables or legacy) and the `NET_ADMIN` right for the initContainer.

**Checking**: `kubectl -n neo logs deploy/neo -c mcp` must not say "no MCP server can start (mcp_cgroup_failed)"; `-c net-guard` (an initContainer, `--previous` is not needed) shows the two "net-guard: …" lines.

**Tried on K3s**: the daemon starting, and the guard (from uid 10003, the server, the proxy, the cluster's services, its API and the provider's metadata are refused). **Not tried**: a stdio server running, for lack of cgroup v2 on that node.
