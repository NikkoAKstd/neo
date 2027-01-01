# Les secrets du coffre de l'entreprise

neo peut lire ses secrets dans un **dossier**, un fichier par nom. Kubernetes, Docker et les outils habituels des coffres savent remplir un tel dossier : n'importe quel coffre convient.

```yaml
# config.yaml
vault:
  secrets_folder: /run/neo-secrets
```

- Le fichier `ANTHROPIC_API_KEY` donne la valeur de la variable `ANTHROPIC_API_KEY`, et ainsi de suite (le retour à la ligne final est retiré).
- Il **passe avant** `.env`, l'environnement et le coffre de neo : un secret renouvelé n'est jamais masqué par une vieille copie. Les réglages montrent ces clés comme venant du coffre de l'entreprise ; elles se changent là-bas, pas dans neo.
- Chaque valeur est relue à l'usage : l'appel suivant a la nouvelle. Si le dossier est illisible, neo garde les dernières valeurs en mémoire et le Docteur le dit.
- Le dossier doit être hors des dossiers de données et personnel de neo, lisible par le seul utilisateur du serveur. L'agent et ses outils tournent sous un autre utilisateur et ne peuvent pas le lire ; ses valeurs sont masquées dans les sorties d'outils.
- Mettez `NEO_VAULT_KEY` dans le dossier pour donner sa clé au coffre de neo. Pour changer cette clé : `neo-server vault-rekey FICHIER_DE_LA_NOUVELLE_CLE`, puis donnez la nouvelle clé au serveur et redémarrez-le. Le fichier du coffre est remplacé en une fois, et l'ancienne clé n'ouvre alors plus rien.
- Lus une fois au démarrage (redémarrer après un renouvellement) : l'adresse de la base, les identifiants du proxy et les connexions Slack et Teams.

## Azure Key Vault sur AKS

Avec le pilote Secrets Store CSI et le fournisseur Azure :

```yaml
apiVersion: secrets-store.csi.x-k8s.io/v1
kind: SecretProviderClass
metadata: { name: neo-vault }
spec:
  provider: azure
  parameters:
    keyvaultName: mon-coffre
    tenantId: 00000000-0000-0000-0000-000000000000
    clientID: 00000000-0000-0000-0000-000000000000   # identité de charge de travail
    objects: |
      array:
        - |
          objectName: anthropic-api-key
          objectAlias: ANTHROPIC_API_KEY
          objectType: secret
```

```yaml
# valeurs du chart neo
secrets:
  folder: { secretProviderClass: neo-vault }
config: |
  vault: { secrets_folder: /run/neo-secrets }
```

Activez la rotation des secrets dans le pilote pour qu'une valeur renouvelée arrive dans le dossier.

## HashiCorp Vault

Avec le [Vault Secrets Operator](https://developer.hashicorp.com/vault/docs/platform/k8s/vso), qui tient un Secret Kubernetes à jour :

```yaml
apiVersion: secrets.hashicorp.com/v1beta1
kind: VaultStaticSecret
metadata: { name: neo-vault }
spec:
  type: kv-v2
  mount: secret
  path: neo          # ses clés sont des noms de variables : ANTHROPIC_API_KEY, ...
  destination: { name: neo-company-secrets, create: true }
  refreshAfter: 60s
```

```yaml
secrets:
  folder: { secretName: neo-company-secrets }
```

Sur un serveur sans Kubernetes, l'agent Vault écrit le même dossier avec un gabarit par fichier.
