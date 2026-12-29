# Kubernetes: where the agent's commands run

By default, the agent's commands run in a container of neo's own pod. The chart can also run them **in other pods**: one for everyone, one per profile, or one per subagent. It is a setting, `tools.mode`; without it nothing changes.

Start with an installation where the [tools are enabled](kubernetes-options.md#enabling-the-tools): everything on that page (memory, network, cgroup v2, privileged namespace) stays true in the four modes.

## Choosing a mode

| `tools.mode` | Where commands run | Choose it when |
|---|---|---|
| `sidecar` (default) | a container of neo's pod | one server, a few people: the simplest and the lightest |
| `separate` | one other pod | a heavy build must not weigh on neo, or neo's pod must have no special right |
| `profiles` | one pod and one volume per listed profile | several teams or projects must not share files, memory or disk |
| `agents` | like `separate` or `profiles`, plus a temporary pod for each subagent | many heavy subagents in parallel, on a cluster with memory to spare |

On a single 8 GB VPS, `sidecar` or `separate` is enough. `agents` really pays off with several nodes.

Changing the mode is a `helm upgrade`: the agent's files (volume `neo-tools-work`) are kept, and `config.yaml` does not change. Running commands are interrupted.

These modes need a version of neo **later than 1.21.1**, chart and image.

## One separate pod

```yaml
tools:
  enabled: true
  mode: separate
```

```
 pod neo                                              pod neo-tools
 server ─▶ /run/neo/tools.sock ─▶ link ═══ TLS ═══▶ link ─▶ tools (the commands)
```

neo's pod then has no special right: only `neo-tools` needs the privileged start described in [Enabling the tools](kubernetes-options.md#enabling-the-tools). Both `link` containers are tiny (16 MiB). If the tools' pod restarts, neo reconnects by itself.

## One pod per profile

```yaml
tools:
  enabled: true
  mode: profiles
  profiles: [dev, legal]
```

- Each listed [profile](../administration/isolated-tools.md#6-one-tools-daemon-per-profile) gets its pod (`neo-tools-dev`) and its volume (`neo-tools-work-dev`), each with the size and the memory set under `tools`. The `default` profile always has its own, `neo-tools`.
- **A profile that is not listed has no tools**: its commands are refused with a message naming `tools.profiles`. Add it to the list, then `helm upgrade`.
- Names: `a-z`, `0-9` and `-`, 20 characters at most.
- **Coming from another mode**, the files of these profiles stay in `neo-tools-work`; their new volume starts empty. Push or copy what matters first.
- A profile removed from the list loses its pod; its volume is kept.

## One pod per subagent

```yaml
tools:
  enabled: true
  mode: agents
  # profiles: [dev]      # optional: also one pod per profile
  agents:
    max: 3               # pods at once
    resources:           # otherwise those of `tools.resources`
      requests: { cpu: 100m, memory: 256Mi }
      limits: { memory: 2Gi }
```

When the agent [delegates](../config.md#delegation--sub-agents) tasks, each subagent gets its own pod at its first tool call, and the pod is removed when it ends. The conversation itself keeps the pod `neo-tools`.

- **The files are the same** as the conversation's: a subagent works on the same volume. What it leaves in `/tmp`, or running in the background, disappears with its pod.
- **Count the memory**: `max` times the limit. When all the places are taken, the next subagent waits up to 5 minutes, then its tools are refused with the reason.
- **Allow a few seconds** for a pod to start, more the first time on a node (the image must be downloaded). A pod that cannot start (no memory left, for example) says why in the conversation.
- **On several nodes**: a `ReadWriteOnce` volume is mounted on one node, so the subagents' pods stay on that one. With a storage class that offers it, set `workspace: {accessMode: ReadWriteMany, className: ...}` **at installation**: the pods then spread over the nodes.

This mode gives neo a right on the cluster: creating and deleting pods in its namespace. It is narrow:

- only the `agents` container has it, not the server: the server can only say for which profile, never which image or command;
- the cluster itself refuses any pod but the one planned by the chart (`ValidatingAdmissionPolicy`). Installing it takes the right to create such policies; without it, set `agents: {admissionPolicy: false}`;
- a forgotten pod is removed with neo's pod, and stops by itself after 4 h 30.

## The link between pods

It is encrypted, and each side proves who it is with a certificate created at installation (Secrets `neo-link-tools` and `neo-link-server`, valid ten years). The key of a tools' pod does not open another one. The commands see neither the keys nor the link.

- **Argo CD, Flux, `helm template`**: they would draw new keys each time. Provide your own Secrets, with `tls.crt`, `tls.key` and `ca.crt` (the authority of the **other** side); the tools' certificate must carry the name `neo-tools`:

  ```yaml
  tools:
    link: { toolsSecret: my-tools-tls, serverSecret: my-server-tls }
  ```

- **New keys**: delete both Secrets, run `helm upgrade`, then `kubectl -n neo rollout restart deploy`.
- A `NetworkPolicy` only lets neo's pod in, and nothing out when the commands have no network. K3s enforces it; some cluster networks do not.

## Checking

```bash
kubectl -n neo get pods                                   # neo, neo-tools…, and neo-agent-… during a delegation
kubectl -n neo logs deploy/neo-tools -c tools             # commands refused? the reason is there
kubectl -n neo logs deploy/neo -c agents                  # a subagent's pod that did not start
```

Then ask the agent to run `cat /etc/hostname`: it answers with the name of the pod where its commands run.
