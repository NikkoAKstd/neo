# Kubernetes: enabling the tools

Commands, files and external harnesses in the cluster. In a pod of their own: [tools in other pods](kubernetes-tools-pods.md). The rest: [Kubernetes options](kubernetes-options.md).

Without tools, the agent can only talk, search the web and read pages, with one card per site. To give it the shell, files, `execute_code` and pages without a card, set in `values.yaml`:

```yaml
tools:
  enabled: true
```

then allow privileged pods in the namespace (`kubectl label namespace neo pod-security.kubernetes.io/enforce=privileged --overwrite`) and apply: `helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`. On a volume that is **already initialized**, `config.yaml` is no longer seeded: add `tools: {enabled: true, socket: /run/neo/tools.sock}` to it, from the web interface or with `kubectl exec`, then restart.

The commands share 1 GiB of memory by default. To install or build projects, add `resources: {requests: {cpu: 100m, memory: 512Mi}, limits: {memory: 4Gi}}` under `tools`: [more memory for the commands](../administration/isolated-tools.md#more-memory-for-the-commands).

The pod then gets a second container, `tools`. The agent's commands run **there**, never in the server's container:

```
 neo container (uid 10001)                       tools container (uid 10002, no capability at all)
 /data, model keys, configuration         ───▶     neo-toolrunner + the agent's commands
 server 127.0.0.1:9119                   socket    workspaces on their volume (10 Gi), /tmp (512 Mi)
                                  /run/neo/tools.sock
```

**Why this is not the same level of confinement as on a VPS.** The guarantees given by systemd are rebuilt one by one, but the `tools` container pays a price that the default mode does not:

| What the VPS does | Here |
|---|---|
| The socket is only open to the server (`.socket` unit) | The daemon checks the uid of each peer (`SO_PEERCRED`, option `--peer-uid 10001`): the commands (uid 10002) and any other container in the pod are refused, even if the file's permissions would let them through. Without this, a command could call the tools **without going through the server's checks** |
| One cgroup v2 per command (memory, processes, CPU), delegated by `Delegate=yes` | The runtime mounts `/sys/fs/cgroup` read-only: the entrypoint remounts it writable, hands it to uid 10002, then drops all its capabilities (`setpriv`, emptied bounding set, `no_new_privs`) |
| An empty network namespace per call | Same, and **mandatory**: the commands share the pod's loopback, and so the server (which trusts the identity the proxy passes to it). The commands' network is therefore `deny` (no access) or `allowlist` (`tools.network: {mode: allowlist, allow: [api.example.com:443]}`), never `open`. If the node refuses the namespace, the call is refused, not run without isolation |
| No secret and no `/data` visible to the commands | A separate container: no `/data`, no `neo-llm` Secret, no service account token (disabled) |

The `tools` container therefore needs:

- the namespace set to **`pod-security.kubernetes.io/enforce: privileged`** (you set it, see above): `CAP_SYS_ADMIN` during the first milliseconds, `seccompProfile`/`appArmorProfile` set to `Unconfined`, `allowPrivilegeEscalation: true`. Keep this for a dedicated namespace;
- nodes on **cgroup v2** (the default since Kubernetes 1.25 on recent distributions) whose kernel allows unprivileged user namespaces. Ubuntu 24.04 restricts them through AppArmor (`kernel.apparmor_restrict_unprivileged_userns`): set it to 0 on those nodes, otherwise `shell_exec` is refused ("fail closed");
- a runtime that does not hide them (gVisor and Kata do not work as they are: no delegated cgroup).

**Checking.** `kubectl -n neo logs deploy/neo -c tools` should only show warnings about what the node does not offer: "cgroup v2 is not mounted" or "shell_exec and execute_code are disabled" means that the confinement could not be set up and that **commands are refused** (file tools are still served). Then ask the agent to run `id`: `uid=65534(nobody)`, no network: the command runs in its own user namespace, where its real uid (10002) has no name.

**Current limits.** In this pod, one daemon serves all the profiles; [`tools.mode`](kubernetes-tools-pods.md) gives each its own pod, or takes the commands out of neo's pod. **stdio** MCP servers have [their own page](kubernetes-mcp.md).

**Tried on K3s**: the agent's files kept in a new pod, after an upgrade and after `helm uninstall`, the container starting and dropping its rights, the file tools from a conversation, `/data` out of reach, admission by Pod Security, and commands being refused on a node without cgroup v2.

**Tried [at each version](../contributing/real-conditions.md)** in a throwaway cluster (kind, on Ubuntu): an approved command, in its cgroup and without network. A cluster can still refuse it: check yours with the `id` test above.

Up to version 1.19.0, commands could stay refused after a start of the pod ("Device or resource busy" in the logs of `tools`): delete the pod, the next one starts again.

## The agent's files

The agent's files and projects are on their own volume, `neo-tools-work` (10 Gi): they stay when the pod is replaced, on an upgrade for example, and after `helm uninstall`. To choose its size, in `values.yaml`:

```yaml
tools:
  enabled: true
  workspace:
    size: 30Gi            # Mi, Gi or Ti
    # className: fast     # otherwise storage.className, then the cluster's default class
    # existingClaim: ...  # a volume you already have
    # persistent: false   # a temporary folder, emptied with the pod
```

- **The size is also the quota of the file tools**, for each profile. A command can write more: it is then the volume that stops it, if your storage enforces sizes. The default storage of K3s (`local-path`) does **not**: a project can fill the node's disk. Watch it with `kubectl -n neo exec deploy/neo -c tools -- df -h /var/lib/neo-tools`.
- **Choose the size at installation.** Enlarging later needs a storage class that allows it (`allowVolumeExpansion`); otherwise `helm upgrade` is refused. `local-path` does not allow it; since it enforces no size either, add `existingClaim: neo-tools-work` next to the new `size`: the volume and its files stay, only the quota changes.
- **Upgrading from 1.21.1 or earlier**: these files were in a temporary folder of 2 Gi. Push or copy what matters before the first upgrade, the volume starts empty.
- **Backup**: this volume is not in the archives of `neo backup`. Take a snapshot of it, or push the projects to Git.
- **With two pods** ([high availability](kubernetes-options.md#high-availability-postgresql)), the folder stays temporary unless you name a **ReadWriteMany** storage class or volume here (`className` or `existingClaim`).

## External harnesses (Claude Code, Codex...)

Without anything more, an external harness is started by the server, under its uid, and only an administrator can use it. `engine.enabled: true` adds the `neo-toolrunner --engine` daemon to the pod in **its own container with its own uid (10004)**, distinct from the server (10001), the tools daemon (10002) and the MCP daemon (10003), with their volumes, their sub-cgroup per turn and a network guard (`net-guard-engine`, initContainer: no pod loopback, no private networks, no provider metadata; the Internet stays open):

1. set `engine: {enabled: true}` in `values.yaml`, allow privileged pods in the namespace, and apply (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`);
2. on an initialized volume, add `engines: {sandbox: true, socket: /run/neo-engine/engine.sock}` to `config.yaml` (and `allow_operators: true` for operators);
3. **pin the CLI's version**: `engine.npmPackages: "@anthropic-ai/claude-code@X.Y.Z"` (without a number, each start of the pod takes the latest published one).

The chart does not offer extra folders for the harnesses: each session only has its private space. Like `tools` and `mcp`, the container starts as root with `CAP_SYS_ADMIN` to delegate the cgroup, then drops everything. **Tried on K3s**: installing the CLI's packages, the guard and the daemon starting; not a harness running, for lack of cgroup v2 on that node (see [the harnesses' threat model](../fr/contributing/security/threat-model-engine.md), in French).
