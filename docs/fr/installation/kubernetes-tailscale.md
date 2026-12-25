# Installer neo sur Kubernetes, accès par Tailscale

**Pour qui** : vous avez un cluster Kubernetes et les personnes qui utiliseront neo sont dans votre réseau Tailscale (*tailnet*). Rien n'est exposé hors de ce réseau : ni Service, ni Ingress.

Si vos utilisateurs se connectent plutôt avec l'annuaire de l'entreprise : [Kubernetes + SSO](kubernetes-sso.md).

> **À savoir.** L'image a été construite et lancée, et le chart Helm validé contre les schémas de Kubernetes 1.30. Ce déploiement n'a **jamais tourné sur un vrai cluster**. Essayez-le d'abord hors production.

## Ce qu'il vous faut

- Un cluster Kubernetes (1.30 ou plus), `kubectl` et [Helm](https://helm.sh) 3.
- Une clé d'authentification Tailscale **réutilisable**, de préférence avec une étiquette (`tag:…`) pour que l'appareil n'appartienne à personne. HTTPS doit être activé dans le tailnet.
- Une clé d'API pour le modèle.

Ce déploiement installe le serveur **seul** : conversations, mémoire, Kanban, salons, tâches planifiées, serveurs MCP distants, interface web. Les outils de l'agent (fichiers, commandes, code) s'ajoutent [en option](kubernetes-options.md#activer-les-outils), car ils demandent des droits élevés sur le cluster.

## Installer

Chaque version stable publie le chart, qui prend l'image de la même version.

1. **Créez l'espace de noms et les secrets**:

   ```bash
   kubectl create namespace neo
   kubectl label namespace neo pod-security.kubernetes.io/enforce=restricted
   kubectl -n neo create secret generic neo-llm --from-literal=OPEN_ROUTER_KEY=sk-or-...
   kubectl -n neo create secret generic neo-tailscale --from-literal=TS_AUTHKEY=tskey-auth-...
   ```

2. **Écrivez vos réglages**, `values.yaml`:

   ```yaml
   variant: tailscale
   allowedLogins: [you@example.com]   # logins Tailscale ; une liste vide est refusée
   llm:
     baseUrl: https://openrouter.ai/api/v1
     model: openai/gpt-4o-mini
     apiKeyEnv: OPEN_ROUTER_KEY
   secrets:
     llm: { existingSecret: neo-llm }
     tailscale: { existingSecret: neo-tailscale }
   # storage: { className: my-class }   # si le cluster n'a pas de classe de stockage par défaut
   ```

3. **Installez**:

   ```bash
   helm install neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml
   ```

   Depuis un clone du dépôt, remplacez l’adresse et `--version` par `deploy/helm/neo` (image `latest`, ou `--set image.tag=…`).

## Vérifier que ça marche

```bash
kubectl -n neo rollout status deploy/neo
kubectl -n neo logs deploy/neo -c neo          # « listening on 127.0.0.1:9119 »
kubectl -n neo logs deploy/neo -c tailscale
```

L'appareil `neo` apparaît dans votre tailnet. Ouvrez `https://neo.<tailnet>.ts.net` et envoyez un message.

« Accès refusé » : votre login n'est pas dans `auth.allowed_logins`.

## Changer la configuration ensuite

Le chart ne pose `config.yaml` qu'au **premier** démarrage. Ensuite, c'est le fichier du volume, `/data/config.yaml`, qui fait foi. Voir [Changer la configuration](kubernetes-options.md#modifier-la-configuration).

## Mettre à jour

1. Sauvegardez le volume `neo-data` (voir [Sauvegarder](kubernetes-options.md#sauvegarder)).
2. `helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`

La base est convertie au démarrage si besoin.

## Revenir en arrière

`helm rollback neo -n neo`. **Limite** : une version plus ancienne refuse une base déjà convertie par une plus récente ; il faut alors restaurer aussi le volume.

## Désinstaller

```bash
helm uninstall neo -n neo
```

Les volumes, donc vos données, sont **gardés**. `kubectl delete namespace neo` les supprime aussi. Retirez ensuite l'appareil `neo` dans la console Tailscale.

## Et ensuite

- [Options communes à Kubernetes](kubernetes-options.md) : outils de l'agent, serveurs MCP locaux, haute disponibilité, proxy LiteLLM.
- [Configurer les modèles et les budgets](../config.md).
- [Découvrir l'interface web](../web.md).
