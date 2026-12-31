# Installer neo sur Kubernetes, connexion par SSO

**Pour qui** : vous avez un cluster Kubernetes et vos utilisateurs se connectent avec l'annuaire de l'entreprise : **Okta, Entra ID, Keycloak, Google Workspace**, ou tout fournisseur compatible OIDC (*OpenID Connect*, le standard de connexion unique).

Un `Ingress` HTTPS mène à `oauth2-proxy`, un programme qui gère la connexion et tourne dans le même pod que neo. Lui seul peut joindre le serveur.

> **À savoir.** Cette page a été suivie pas à pas sur un cluster [K3s](https://k3s.io) à un nœud (Kubernetes 1.37, Traefik, Dex comme fournisseur d'identité) : installation, connexion, refus, mise à jour et retour arrière. Votre Ingress et votre fournisseur peuvent se comporter autrement : regardez de près la première connexion. Pour essayer le parcours SSO sur votre poste avant : [banc d'essai local](../../../deploy/local-sso/README.md).

## Ce qu'il vous faut

- Un cluster Kubernetes (1.30 ou plus), `kubectl`, [Helm](https://helm.sh) 3, un contrôleur d'Ingress et un certificat pour votre nom de domaine.
- Le droit de déclarer une application chez votre fournisseur d'identité.
- Une clé d'API pour le modèle.

Ce déploiement installe le serveur **seul** : conversations, mémoire, Kanban, salons, tâches planifiées, serveurs MCP distants, interface web. Les outils de l'agent (fichiers, commandes, code) s'ajoutent [en option](kubernetes-tools.md), car ils demandent des droits élevés sur le cluster.

## Installer

1. **Déclarez l’application** chez le fournisseur d’identité : type « application web », flux « authorization code », client *confidentiel*. L’adresse de redirection est `https://<hôte>/oauth2/callback`, où `<hôte>` est le nom de l’Ingress. Notez l’identifiant et le secret du client, et l’adresse de l’émetteur (*issuer*).

2. **Créez l’espace de noms et les secrets**:

   ```bash
   kubectl create namespace neo
   kubectl label namespace neo pod-security.kubernetes.io/enforce=restricted
   kubectl -n neo create secret generic neo-llm --from-literal=OPEN_ROUTER_KEY=sk-or-...
   kubectl -n neo create secret generic neo-sso \
     --from-literal=OAUTH2_PROXY_CLIENT_SECRET=... \
     --from-literal=OAUTH2_PROXY_COOKIE_SECRET="$(python3 -c 'import os,base64;print(base64.urlsafe_b64encode(os.urandom(32)).decode())')"
   ```

3. **Écrivez vos réglages**, `values.yaml`:

   ```yaml
   variant: ingress
   allowedLogins: ["*@example.com"]   # adresses e-mail, ou tout un domaine
   llm:
     baseUrl: https://openrouter.ai/api/v1
     model: openai/gpt-4o-mini
     apiKeyEnv: OPEN_ROUTER_KEY
   secrets:
     llm: { existingSecret: neo-llm }
     sso: { existingSecret: neo-sso }
   ingress:
     host: neo.example.com
     className: nginx
     tlsSecretName: neo-tls
     # annotations: { cert-manager.io/cluster-issuer: letsencrypt }
   sso:
     env:
       OAUTH2_PROXY_OIDC_ISSUER_URL: https://example.okta.com/oauth2/default
       OAUTH2_PROXY_CLIENT_ID: <client id>
       OAUTH2_PROXY_EMAIL_DOMAINS: example.com
   ```

   Le chart écrit l'adresse de redirection d'après `ingress.host`, ainsi que l'`identity_header` du serveur. Les annotations par défaut allongent les délais de nginx pour le WebSocket du chat ; avec un autre contrôleur, réglez l'équivalent.

4. **Installez**:

   ```bash
   helm install neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml
   ```

   Depuis un clone du dépôt, remplacez l’adresse et `--version` par `deploy/helm/neo`.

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

Ce sont des clés de `sso.env` dans `values.yaml` ; le chart écrit lui-même l'adresse de redirection.

**Okta** (serveur d'autorisation `default` ou personnalisé ; application OIDC « Web ») :

```yaml
OAUTH2_PROXY_PROVIDER: oidc
OAUTH2_PROXY_OIDC_ISSUER_URL: https://<org>.okta.com/oauth2/default
OAUTH2_PROXY_CLIENT_ID: <client id>
OAUTH2_PROXY_EMAIL_DOMAINS: example.com
# Groupes (facultatif) : ajoutez la revendication « groups » au serveur d'autorisation, puis
# OAUTH2_PROXY_SCOPE: openid email profile groups
# OAUTH2_PROXY_ALLOWED_GROUPS: neo
```

**Microsoft Entra ID** (inscription d'application, plateforme « Web », secret client) :

```yaml
OAUTH2_PROXY_PROVIDER: oidc
OAUTH2_PROXY_OIDC_ISSUER_URL: https://login.microsoftonline.com/<tenant id>/v2.0
OAUTH2_PROXY_CLIENT_ID: <application (client) id>
OAUTH2_PROXY_EMAIL_DOMAINS: example.com
# La revendication « email » n'est pas toujours présente : ajoutez-la (Configuration des jetons > revendication
# facultative `email`) ou lisez le nom d'utilisateur :
# OAUTH2_PROXY_OIDC_EMAIL_CLAIM: preferred_username
# Groupes : l'identifiant d'objet du groupe, OAUTH2_PROXY_ALLOWED_GROUPS=<object id>
```

**Keycloak** (client OpenID Connect, « Client authentication » activée, URI de redirection valide) :

```yaml
OAUTH2_PROXY_PROVIDER: keycloak-oidc
OAUTH2_PROXY_OIDC_ISSUER_URL: https://<keycloak>/realms/<realm>
OAUTH2_PROXY_CLIENT_ID: <client id>
OAUTH2_PROXY_EMAIL_DOMAINS: example.com
# Groupes : un mappeur « Group Membership » dans le client, puis OAUTH2_PROXY_ALLOWED_GROUPS=/neo
```

**Google Workspace, Authentik, Auth0, Dex…** : `OAUTH2_PROXY_PROVIDER=oidc` et l'`issuer` du fournisseur
(`https://accounts.google.com` pour Google, avec `OAUTH2_PROXY_EMAIL_DOMAINS=<votre domaine>`). GitHub : `OAUTH2_PROXY_PROVIDER=github`.
Toutes les options d'oauth2-proxy se posent ainsi, sous la forme `OAUTH2_PROXY_<OPTION>` (voir sa documentation).

## Ouvrir des routes au-delà de la page de connexion

Certains appels ne viennent pas d'un navigateur : ils prouvent leur droit à neo, pas au SSO. Il faut alors dire à `oauth2-proxy` de les laisser passer, avec `OAUTH2_PROXY_SKIP_AUTH_ROUTES` sous `sso.env` dans `values.yaml`. **Une seule ligne** pour tout ce que vous ouvrez, séparé par des virgules :

| Pour | À ajouter |
|---|---|
| Le terminal, `neo --server` | `POST=^/auth/native/token$,POST=^/api/auth/ws-ticket$,GET=^/api/ws$,GET=^/api/model/options$,POST=^/api/chat/image-upload$` |
| Un autre agent, [`neo mcp serve --server`](../mcp-serve.md), en plus de la ligne du terminal | `GET=^/api/sessions(/search\|/[A-Za-z0-9_-]+/messages)?$,GET=^/api/files/read$,GET=^/api/projects(/[A-Za-z0-9_-]+/documents)?$,GET=^/api/plugins/kanban/(board\|tasks/[A-Za-z0-9_-]+)$` |
| Les [webhooks entrants](../webhooks.md) | `POST=^/api/hooks/` |
| Le [provisionnement SCIM](../enterprise.md) | `^/scim/` |
| [Microsoft Teams](../chat.md) ([réseau privé](kubernetes-private.md)) | `POST=^/api/chat/teams$` |

(Dans ce tableau, `\|` se copie `|`.) N'ouvrez rien d'autre, et gardez `OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true` : sans lui, une requête qui passe par ces routes pourrait se donner l'identité de son choix.

### Ouvrir le terminal : `neo --server`

Mettez la ligne du tableau sous `sso.env` dans `values.yaml`, puis réappliquez (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`). Rien à changer chez le fournisseur d'identité : Okta, Entra ID, Keycloak et les autres voient la même application et la même adresse de redirection.

Chaque personne lance ensuite, sur sa machine :

```bash
neo --server https://<hôte>
```

Son navigateur s'ouvre sur la page de connexion de l'entreprise, puis lui dit de revenir au terminal. Les commandes suivantes ne demandent plus rien pendant 12 heures. Détail : [serveur distant](../cli/remote.md).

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

Le chart ne pose `config.yaml` qu'au **premier** démarrage. Après, c'est le fichier du volume, `/data/config.yaml`, qui compte. Voir [Modifier la configuration](kubernetes-options.md#modifier-la-configuration).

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

Le volume, donc vos données, est **gardé** ; `kubectl delete namespace neo` le supprime aussi. Retirez aussi l'application chez le fournisseur d'identité.

## Et ensuite

- [Options communes à Kubernetes](kubernetes-options.md) : outils de l'agent, serveurs MCP locaux, haute disponibilité, proxy LiteLLM.
- [Mode entreprise](../enterprise.md) : conversations cloisonnées, rôles, SCIM, audit.
- [Configurer les modèles et les budgets](../config.md).
