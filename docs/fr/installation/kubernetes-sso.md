# Installer neo sur Kubernetes, connexion par SSO

**Pour qui** : vous avez un cluster Kubernetes et vos utilisateurs se connectent avec l'annuaire de l'entreprise : **Okta, Entra ID, Keycloak, Google Workspace**, ou tout fournisseur compatible OIDC (*OpenID Connect*, le standard de connexion unique).

Un `Ingress` HTTPS mène à `oauth2-proxy`, un programme qui gère la connexion et tourne dans le même pod que neo. Lui seul peut joindre le serveur.

> **À savoir.** L'image a été construite et lancée, et les fichiers de déploiement validés contre les schémas de Kubernetes 1.30. Ce déploiement n'a **jamais tourné sur un vrai cluster** : regardez de près la première connexion. Pour essayer le parcours SSO sur votre poste avant : [banc d'essai local](../../../deploy/local-sso/README.md).

## Ce qu'il vous faut

- Un cluster Kubernetes, `kubectl`, un contrôleur d'Ingress et un certificat pour votre nom de domaine.
- Un registre d'images où vous pouvez publier, et Docker avec BuildKit pour construire l'image.
- Le droit de déclarer une application chez votre fournisseur d'identité.
- Une clé d'API pour le modèle.

Ce déploiement installe le serveur **seul** : conversations, mémoire, Kanban, salons, tâches planifiées, serveurs MCP distants, interface web. Les outils de l'agent (fichiers, commandes, code) s'ajoutent [en option](kubernetes-options.md#activer-les-outils), car ils demandent des droits élevés sur le cluster.

## Installer

1. **Déclarez l'application** chez le fournisseur d'identité : type « application web », flux « authorization code », client *confidentiel*. L'adresse de redirection est `https://<hôte>/oauth2/callback`, où `<hôte>` est le nom de l'Ingress. Notez l'identifiant et le secret du client, et l'adresse de l'émetteur (*issuer*).

2. **Choisissez l'image.** Chaque release publie `ghcr.io/nikkoakstd/neo:X.Y.Z` (amd64 et arm64) : prenez-la telle quelle. Pour faire tourner vos propres changements, construisez-la et publiez-la depuis le dépôt :

   ```bash
   scripts/docker-build.sh --push --tag registre.example.com/neo:X.Y.Z
   ```

3. **Préparez les fichiers** (git les ignore) :

   ```bash
   cd deploy/kubernetes/ingress
   cp llm.env.example llm.env                  # la clé du modèle
   cp sso.env.example sso.env                  # le fournisseur : voir les recettes plus bas
   cp sso-secret.env.example sso-secret.env    # secret du client et secret du cookie
   ```

   La commande qui génère le secret du cookie est dans `sso-secret.env.example`. Le nom de la variable dans `llm.env` doit être celui de `llm.api_key_env` dans `config.seed.yaml`.

4. **Réglez `config.seed.yaml`** : `auth.allowed_logins` reçoit des adresses e-mail, ou `*@example.com` pour tout un domaine. Une liste vide refuse tout le monde. Ajustez aussi `llm:`. Laissez `identity_header: x-forwarded-email`.

5. **Réglez `ingress.yaml`** : le nom d'hôte (à deux endroits), `ingressClassName` et le certificat (Secret `neo-tls`, ou l'annotation cert-manager). Les annotations nginx allongent les délais pour le WebSocket du chat ; avec un autre contrôleur, réglez l'équivalent.

6. **Indiquez votre image** dans `kustomization.yaml`, section `images:`. Si le cluster n'a pas de stockage par défaut, ajoutez `storageClassName` dans `deploy/kubernetes/base/storage.yaml`.

7. **Déployez**, depuis la racine du dépôt :

   ```bash
   kubectl apply -k deploy/kubernetes/ingress
   ```

### Deux verrous

Une personne doit passer les deux :

- `OAUTH2_PROXY_EMAIL_DOMAINS` (et `OAUTH2_PROXY_ALLOWED_GROUPS`) décide qui peut se **connecter** ;
- `auth.allowed_logins` décide qui est **admis** par neo.

## Vérifier que ça marche

```bash
kubectl -n neo rollout status deploy/neo
kubectl -n neo logs deploy/neo -c neo            # « listening on 127.0.0.1:9119 », puis
                                                 # « auth: identity from the header "x-forwarded-email" »
kubectl -n neo logs deploy/neo -c oauth2-proxy
```

Ouvrez l'adresse de l'Ingress : vous passez par la page de connexion de l'entreprise, puis revenez sur neo.

« Accès refusé » après une connexion réussie : l'adresse e-mail n'est pas dans `auth.allowed_logins`.

## Recettes par fournisseur (`sso.env`)

**Okta** (serveur d'autorisation `default` ou personnalisé ; application OIDC « Web ») :

```
OAUTH2_PROXY_PROVIDER=oidc
OAUTH2_PROXY_OIDC_ISSUER_URL=https://<org>.okta.com/oauth2/default
OAUTH2_PROXY_CLIENT_ID=<client id>
OAUTH2_PROXY_REDIRECT_URL=https://<hôte>/oauth2/callback
OAUTH2_PROXY_EMAIL_DOMAINS=example.com
# Groupes (facultatif) : ajoutez la revendication « groups » au serveur d'autorisation, puis
# OAUTH2_PROXY_SCOPE=openid email profile groups
# OAUTH2_PROXY_ALLOWED_GROUPS=neo
```

**Microsoft Entra ID** (inscription d'application, plateforme « Web », secret client) :

```
OAUTH2_PROXY_PROVIDER=oidc
OAUTH2_PROXY_OIDC_ISSUER_URL=https://login.microsoftonline.com/<tenant id>/v2.0
OAUTH2_PROXY_CLIENT_ID=<application (client) id>
OAUTH2_PROXY_REDIRECT_URL=https://<hôte>/oauth2/callback
OAUTH2_PROXY_EMAIL_DOMAINS=example.com
# La revendication « email » n'est pas toujours présente : ajoutez-la (Configuration des jetons > revendication
# facultative `email`) ou lisez le nom d'utilisateur :
# OAUTH2_PROXY_OIDC_EMAIL_CLAIM=preferred_username
# Groupes : l'identifiant d'objet du groupe, OAUTH2_PROXY_ALLOWED_GROUPS=<object id>
```

**Keycloak** (client OpenID Connect, « Client authentication » activée, URI de redirection valide) :

```
OAUTH2_PROXY_PROVIDER=keycloak-oidc
OAUTH2_PROXY_OIDC_ISSUER_URL=https://<keycloak>/realms/<realm>
OAUTH2_PROXY_CLIENT_ID=<client id>
OAUTH2_PROXY_REDIRECT_URL=https://<hôte>/oauth2/callback
OAUTH2_PROXY_EMAIL_DOMAINS=example.com
# Groupes : un mappeur « Group Membership » dans le client, puis OAUTH2_PROXY_ALLOWED_GROUPS=/neo
```

**Google Workspace, Authentik, Auth0, Dex…** : `OAUTH2_PROXY_PROVIDER=oidc` et l'`issuer` du fournisseur
(`https://accounts.google.com` pour Google, avec `OAUTH2_PROXY_EMAIL_DOMAINS=<votre domaine>`). GitHub : `OAUTH2_PROXY_PROVIDER=github`.
Toutes les options d'oauth2-proxy se posent ainsi, sous la forme `OAUTH2_PROXY_<OPTION>` (voir sa documentation).

## Ouvrir des routes au-delà de la page de connexion

Certains appels ne viennent pas d'un navigateur : ils prouvent leur droit à neo, pas au SSO. Il faut alors dire à `oauth2-proxy` de les laisser passer, avec `OAUTH2_PROXY_SKIP_AUTH_ROUTES` dans `sso.env`. **Une seule ligne** pour tout ce que vous ouvrez, séparé par des virgules :

| Pour | À ajouter |
|---|---|
| Le terminal, `neo --server` | `POST=^/auth/native/token$,POST=^/api/auth/ws-ticket$,GET=^/api/ws$,GET=^/api/model/options$,POST=^/api/chat/image-upload$` |
| Un autre agent, [`neo mcp serve --server`](../mcp-serve.md), en plus de la ligne du terminal | `GET=^/api/sessions(/search\|/[A-Za-z0-9_-]+/messages)?$,GET=^/api/files/read$,GET=^/api/projects(/[A-Za-z0-9_-]+/documents)?$,GET=^/api/plugins/kanban/(board\|tasks/[A-Za-z0-9_-]+)$` |
| Les [webhooks entrants](../webhooks.md) | `POST=^/api/hooks/` |
| Le [provisionnement SCIM](../enterprise.md) | `^/scim/` |

(Dans ce tableau, `\|` se copie `|`.) N'ouvrez rien d'autre, et gardez `OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true` : sans lui, une requête qui passe par ces routes pourrait se donner l'identité de son choix.

### Ouvrir le terminal : `neo --server`

Mettez la ligne du tableau dans `sso.env`, puis réappliquez (`kubectl apply -k deploy/kubernetes/ingress`). Rien à changer chez le fournisseur d'identité : Okta, Entra ID, Keycloak et les autres voient la même application et la même adresse de redirection.

Chaque personne lance ensuite, sur sa machine :

```bash
neo --server https://<hôte>
```

Son navigateur s'ouvre sur la page de connexion de l'entreprise, puis lui dit de revenir au terminal. Les commandes suivantes ne demandent plus rien pendant 12 heures. Détail : [serveur distant](../cli.md#serveur-distant--neo---server).

**Ce que cela change** : sur ces cinq routes, neo ne voit plus le cookie du SSO mais un jeton qu'il a lui-même donné après une connexion réussie. Une personne retirée de l'annuaire garde donc l'accès jusqu'à la fin de son jeton, 12 heures au plus ; il ne peut pas être prolongé sans repasser par le SSO. Pour couper tout de suite : le [provisionnement SCIM](../enterprise.md), ou désactivez la personne dans neo.

## Ce qu'il faut protéger

- **Le proxy est la seule porte.** Le serveur croit `X-Forwarded-Email` parce que la connexion vient du loopback du pod.
  N'ajoutez donc au pod **aucun autre conteneur** que vous ne maîtrisez pas, n'activez pas `hostNetwork`, et ne publiez
  aucun Service vers un autre port que `http` (4180, oauth2-proxy). Le serveur ne reçoit rien d'autre : il n'écoute qu'en
  `127.0.0.1`.
- **Le secret du cookie** (`OAUTH2_PROXY_COOKIE_SECRET`) et celui du client ne sortent jamais du Secret Kubernetes.
- **Durée de connexion** : `OAUTH2_PROXY_COOKIE_EXPIRE` (12 h par défaut ici) ; passé ce délai, la personne repasse par l'IdP.
  Retirer quelqu'un de l'annuaire coupe son accès à l'échéance du cookie ; pour le couper tout de suite, retirez-le aussi
  de `auth.allowed_logins` (relue au redémarrage) et redémarrez.
- Une `NetworkPolicy` qui n'admet en entrée que le contrôleur d'Ingress, sur le port 4180, est une bonne seconde barrière.

## Changer la configuration ensuite

`config.seed.yaml` n'est copié qu'au **premier** démarrage. Après, c'est le fichier du volume, `/data/config.yaml`, qui compte. Voir [Modifier la configuration](kubernetes-options.md#modifier-la-configuration).

## Mettre à jour

1. Sauvegardez le volume `neo-data` (voir [Sauvegarder](kubernetes-options.md#sauvegarder)).
2. Choisissez la nouvelle version (ou construisez et publiez votre image).
3. Changez `newTag` dans `kustomization.yaml`, puis `kubectl apply -k deploy/kubernetes/ingress`.

La base est convertie au démarrage si besoin.

## Revenir en arrière

Remettez l'ancien `newTag` et réappliquez. **Limite** : une version plus ancienne refuse une base déjà convertie par une plus récente ; il faut alors restaurer aussi le volume.

## Désinstaller

```bash
kubectl delete -k deploy/kubernetes/ingress
```

**Cette commande supprime l'espace de noms `neo` et son volume, donc toutes vos données.** Pour les garder, supprimez seulement le reste : `kubectl -n neo delete deployment,service,ingress neo`. Retirez aussi l'application chez le fournisseur d'identité.

## Et ensuite

- [Options communes à Kubernetes](kubernetes-options.md) : outils de l'agent, serveurs MCP locaux, haute disponibilité, proxy LiteLLM.
- [Mode entreprise](../enterprise.md) : conversations cloisonnées, rôles, SCIM, audit.
- [Configurer les modèles et les budgets](../config.md).
