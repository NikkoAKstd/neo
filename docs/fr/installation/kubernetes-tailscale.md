# Installer neo sur Kubernetes, accès par Tailscale

**Pour qui** : vous avez un cluster Kubernetes et les personnes qui utiliseront neo sont dans votre réseau Tailscale (*tailnet*). Rien n'est exposé hors de ce réseau : ni Service, ni Ingress.

Si vos utilisateurs se connectent plutôt avec l'annuaire de l'entreprise : [Kubernetes + SSO](kubernetes-sso.md).

> **À savoir.** L'image a été construite et lancée, et les fichiers de déploiement validés contre les schémas de Kubernetes 1.30. Ce déploiement n'a **jamais tourné sur un vrai cluster**. Essayez-le d'abord hors production.

## Ce qu'il vous faut

- Un cluster Kubernetes, `kubectl`, et un registre d'images où vous pouvez publier.
- Docker avec BuildKit, pour construire l'image.
- Une clé d'authentification Tailscale **réutilisable**, de préférence avec une étiquette (`tag:…`) pour que l'appareil n'appartienne à personne. Le HTTPS doit être activé dans le tailnet.
- Une clé d'API pour le modèle.

Ce déploiement installe le serveur **seul** : conversations, mémoire, Kanban, salons, tâches planifiées, serveurs MCP distants, interface web. Les outils de l'agent (fichiers, commandes, code) s'ajoutent [en option](kubernetes-options.md#activer-les-outils), car ils demandent des droits élevés sur le cluster.

## Installer

1. **Choisissez l'image.** Chaque release publie `ghcr.io/nikkoakstd/neo:X.Y.Z` (amd64 et arm64) : prenez-la telle quelle. Pour faire tourner vos propres changements, construisez-la et publiez-la depuis le dépôt :

   ```bash
   scripts/docker-build.sh --push --tag registre.example.com/neo:X.Y.Z
   ```

2. **Préparez les secrets.** Ces fichiers restent chez vous, git les ignore :

   ```bash
   cd deploy/kubernetes/tailscale
   cp llm.env.example llm.env                # la clé du modèle
   cp tailscale.env.example tailscale.env    # la clé Tailscale
   ```

   Le nom de la variable dans `llm.env` doit être celui de `llm.api_key_env` dans `config.seed.yaml` (`OPEN_ROUTER_KEY` par défaut).

3. **Réglez `config.seed.yaml`** : dans `auth.allowed_logins`, mettez les logins Tailscale autorisés. Une liste vide refuse tout le monde. Ajustez aussi `llm:` (modèle et adresse).

4. **Indiquez votre image** dans `kustomization.yaml`, section `images:` (`newName: ghcr.io/nikkoakstd/neo`, ou le vôtre, et `newTag`).

5. **Stockage** : si le cluster n'a pas de classe par défaut, ajoutez `storageClassName` dans `deploy/kubernetes/base/storage.yaml` et `tailscale/storage.yaml`.

6. **Déployez**, depuis la racine du dépôt :

   ```bash
   kubectl apply -k deploy/kubernetes/tailscale
   ```

## Vérifier que ça marche

```bash
kubectl -n neo rollout status deploy/neo
kubectl -n neo logs deploy/neo -c neo          # « listening on 127.0.0.1:9119 »
kubectl -n neo logs deploy/neo -c tailscale
```

L'appareil `neo` apparaît dans votre tailnet. Ouvrez `https://neo.<tailnet>.ts.net` et envoyez un message.

« Accès refusé » : votre login n'est pas dans `auth.allowed_logins`.

## Changer la configuration ensuite

`config.seed.yaml` n'est copié qu'au **premier** démarrage. Après, c'est le fichier du volume, `/data/config.yaml`, qui compte. Voir [Modifier la configuration](kubernetes-options.md#modifier-la-configuration).

## Mettre à jour

1. Sauvegardez le volume `neo-data` (voir [Sauvegarder](kubernetes-options.md#sauvegarder)).
2. Choisissez la nouvelle version (ou construisez et publiez votre image).
3. Changez `newTag` dans `kustomization.yaml`, puis `kubectl apply -k deploy/kubernetes/tailscale`.

La base est convertie au démarrage si besoin.

## Revenir en arrière

Remettez l'ancien `newTag` et réappliquez. **Limite** : une version plus ancienne refuse une base déjà convertie par une plus récente ; il faut alors restaurer aussi le volume.

## Désinstaller

```bash
kubectl delete -k deploy/kubernetes/tailscale
```

**Cette commande supprime l'espace de noms `neo` et ses volumes, donc toutes vos données.** Pour les garder, supprimez seulement le déploiement : `kubectl -n neo delete deployment neo`. Retirez ensuite l'appareil `neo` dans la console Tailscale.

## Et ensuite

- [Options communes à Kubernetes](kubernetes-options.md) : outils de l'agent, serveurs MCP locaux, haute disponibilité, proxy LiteLLM.
- [Configurer les modèles et les budgets](../config.md).
- [Découvrir l'interface web](../web.md).
