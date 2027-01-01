# Secrets from the company's vault

neo can read its secrets from a **folder**, one file per name. Kubernetes, Docker and the usual vault tools know how to fill such a folder, so any vault works.

```yaml
# config.yaml
vault:
  secrets_folder: /run/neo-secrets
```

- The file `ANTHROPIC_API_KEY` gives the value of the variable `ANTHROPIC_API_KEY`, and so on (the trailing line break is dropped).
- It **wins over** `.env`, the environment and neo's vault, so a renewed secret is never hidden by an old copy. Settings shows these keys as coming from the company vault; they are changed there, not in neo.
- Each value is read again when used: the next call has the new one. If the folder cannot be read, neo keeps the last values in memory and Doctor says so.
- The folder must be outside neo's data and home folders, readable by the server's user only. The agent and its tools run as another user and cannot read it; its values are masked in tool output.
- Put `NEO_VAULT_KEY` in the folder to give neo's own vault its key. To change that key: `neo-server vault-rekey NEW_KEY_FILE`, then give the new key to the server and restart it. The vault file is replaced in one step, and the former key then opens nothing.
- Read once at startup (a restart is needed after a renewal): the database address, the proxy credentials, and the connections of Slack and Teams.

## Azure Key Vault on AKS

With the Secrets Store CSI driver and the Azure provider:

```yaml
apiVersion: secrets-store.csi.x-k8s.io/v1
kind: SecretProviderClass
metadata: { name: neo-vault }
spec:
  provider: azure
  parameters:
    keyvaultName: my-vault
    tenantId: 00000000-0000-0000-0000-000000000000
    clientID: 00000000-0000-0000-0000-000000000000   # workload identity
    objects: |
      array:
        - |
          objectName: anthropic-api-key
          objectAlias: ANTHROPIC_API_KEY
          objectType: secret
```

```yaml
# values of the neo chart
secrets:
  folder: { secretProviderClass: neo-vault }
config: |
  vault: { secrets_folder: /run/neo-secrets }
```

Turn on secret rotation in the driver so that a renewed value reaches the folder.

## HashiCorp Vault

With the [Vault Secrets Operator](https://developer.hashicorp.com/vault/docs/platform/k8s/vso), which keeps a Kubernetes Secret up to date:

```yaml
apiVersion: secrets.hashicorp.com/v1beta1
kind: VaultStaticSecret
metadata: { name: neo-vault }
spec:
  type: kv-v2
  mount: secret
  path: neo          # its keys are variable names: ANTHROPIC_API_KEY, ...
  destination: { name: neo-company-secrets, create: true }
  refreshAfter: 60s
```

```yaml
secrets:
  folder: { secretName: neo-company-secrets }
```

On a server without Kubernetes, the Vault agent writes the same folder with a template per file.
