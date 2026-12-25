# Kubernetes : fonctionnement et options

Cette page complète les deux modes d'installation sur Kubernetes : [accès par Tailscale](kubernetes-tailscale.md) et [connexion par SSO](kubernetes-sso.md). Commencez par l'un des deux.

| Je veux… | Section |
|---|---|
| comprendre ce qui tourne dans le pod | [Comment ça s'assemble](#comment-ça-sassemble) |
| changer un réglage, sauvegarder, redémarrer, utiliser la CLI | [Au quotidien](#au-quotidien) |
| passer par un proxy LiteLLM | [Proxy LiteLLM](#modèles-derrière-un-proxy-litellm) |
| donner à l'agent des fichiers et des commandes | [Activer les outils](#activer-les-outils) |
| lancer des serveurs MCP locaux | [Serveurs MCP stdio](#serveurs-mcp-stdio) |
| utiliser Claude Code ou Codex comme moteur | [Harnais externes](#harnais-externes-claude-code-codex) |
| ne pas dépendre d'un seul pod | [Haute disponibilité](#haute-disponibilité-postgresql) |
| reprendre une installation Hermes-rust | [Venir de Hermes-rust](#venir-de-hermes-rust) |

Le déploiement utilise [kustomize](https://kustomize.io), intégré à `kubectl`. `deploy/kubernetes/base` est la partie commune et ne s'applique pas seule ; les options sont des *composants* dans `deploy/kubernetes/components`.

> Aucune de ces options n'a tourné sur un vrai cluster. Chaque section dit ce qui a été vérifié.

## Comment ça s'assemble

Le serveur n'écoute que sur l'adresse locale du pod (`127.0.0.1:9119`). Il ne croit l'identité d'une personne que si la requête vient de là, avec l'en-tête posé par le conteneur voisin : `tailscale` ou `oauth2-proxy`.

```
 Tailscale                                         Ingress + SSO
 tailnet (HTTPS)                                   navigateur ─▶ Ingress (HTTPS) ─▶ Service :80
      │                                                                              │
 ┌────┴──── pod ──────────────────────┐            ┌────────────────────────── pod ──┴───────────────┐
 │ tailscale ─▶ 127.0.0.1:9119 ◀ neo│            │ oauth2-proxy :4180 ─▶ 127.0.0.1:9119 ◀ neo    │
 │ (`serve`)   en-tête Tailscale       │            │ (OIDC, cookie) X-Forwarded-Email                  │
 └─────────────────────────────────────┘            └──────────────────────────────────────────────────┘
```

- **Tailscale** : `tailscale serve` pose `Tailscale-User-Login`. Ne jamais activer Tailscale Funnel.
- **Ingress + SSO** : `oauth2-proxy` fait la connexion à l'IdP (OIDC, cookie chiffré), puis transmet les requêtes au
  serveur avec l'e-mail dans `X-Forwarded-Email` — après avoir **retiré** celui que le client aurait envoyé
  (`OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true`, posé dans le manifeste ; ne le désactivez pas). Le serveur le lit parce que
  `auth.identity_header: x-forwarded-email` est réglé dans sa config.
- Les données (`config.yaml`, base SQLite, mémoires, coffre chiffré) sont dans **un seul volume**, monté sur `/data`. Un seul pod tourne à la fois : SQLite n'admet qu'un écrivain.
- Les sondes de santé lancent `curl` dans le conteneur, car le cluster ne peut pas joindre l'adresse locale du pod.

### L'image

`scripts/docker-build.sh --push --tag <registre>/neo:X.Y.Z`, ou `docker build -t <registre>/neo:X.Y.Z .` puis `docker push`.

- BuildKit est requis (caches de `cargo` et de `npm`). Le premier build compile tout le projet : compter une bonne
  dizaine de minutes, beaucoup moins ensuite grâce au cache.
- Trois étages : l'interface (`node:20`), les binaires (`rust:1.94.1`, la version de `rust-toolchain.toml`, `--locked`),
  puis `debian:bookworm-slim` avec `ca-certificates`, `curl` et `git`. L'utilisateur est `10001` (non root), les données
  sont dans `/data` (`NEO_HOME`), l'interface dans `/usr/local/share/neo/web`.
- Une autre architecture : `scripts/docker-build.sh -- --platform linux/arm64` (lent hors machine native).
- Chaque release publie `ghcr.io/nikkoakstd/neo:X.Y.Z` pour amd64 et arm64 ; `latest` désigne la dernière version stable (voir
  `.github/workflows/docker.yml`).

## Au quotidien

### Modifier la configuration

Le plus simple : les réglages de l'interface web, écrits dans `/data/config.yaml`. À la main, copiez le fichier, modifiez-le, renvoyez-le, puis redémarrez :

```bash
POD=$(kubectl -n neo get pod -o name | head -n1 | cut -d/ -f2)
kubectl -n neo cp "$POD:/data/config.yaml" config.yaml -c neo
kubectl -n neo cp config.yaml "$POD:/data/config.yaml" -c neo
```

### Redémarrer

Bouton « Redémarrer le serveur » (*Réglages › Système*). Le pod reste en place, le conteneur est relancé. À faire après l'ajout d'un modèle.

### Utiliser la CLI

```bash
kubectl -n neo exec -it deploy/neo -c neo -- neo
```

### Sauvegarder

Faites un instantané du volume `neo-data` avec votre fournisseur de stockage, ou copiez `/data` avec `kubectl cp`.

### Ressources et réseau

- Demande : 0,1 cœur et 128 Mio. Limite : 512 Mio de mémoire pour le serveur, qui refuse de nouveaux tours vers 300 Mio.
- Le serveur doit joindre votre fournisseur de modèles ; `tailscale`, les serveurs de Tailscale ; `oauth2-proxy`, votre fournisseur d'identité. Une `NetworkPolicy` de sortie doit les laisser passer.

## Modèles derrière un proxy LiteLLM

Si les modèles passent par le proxy LiteLLM de votre entreprise, déclarez-le dans `config.seed.yaml` (bloc `providers:`
commenté, prêt à l'emploi) avec une **clé virtuelle** (`api_key_env`) ou, derrière un SSO, un **jeton de votre IdP** obtenu
par le flux OAuth « client credentials » (`oauth:`) : le serveur le demande, le renouvelle seul et ne le montre jamais.
Dans les deux cas le secret va dans `llm.env` (`LITELLM_API_KEY` ou `LITELLM_CLIENT_SECRET`). Le pod doit pouvoir joindre
le proxy et le point d'accès de jetons de l'IdP (une `NetworkPolicy` d'egress doit les laisser passer). Détails et recettes
Okta, Entra ID, Keycloak : [config.md](../config.md), section `providers`.

## Activer les outils

Sans outils, l'agent ne fait que discuter. Pour lui donner le shell, les fichiers, `execute_code` et `web_fetch`, ajoutez
le **composant** `deploy/kubernetes/components/tools` à la variante choisie :

1. dans `tailscale/kustomization.yaml` ou `ingress/kustomization.yaml`, décommentez
   `components: [../components/tools]` ;
2. dans `config.seed.yaml`, décommentez le bloc `tools:` (`enabled: true`, `socket: /run/neo/tools.sock`). Sur un
   volume **déjà initialisé**, le ConfigMap n'est plus relu : ajoutez ce bloc au `config.yaml` du volume
   (`kubectl -n neo exec -it deploy/neo -c neo -- sh -c 'cat >> /data/config.yaml'`) ou depuis la WebUI,
   puis redémarrez ;
3. `kubectl apply -k deploy/kubernetes/<variante>`. L'image doit être celle de cette version : elle embarque
   `neo-toolrunner`, `python3` et le script `neo-tools-entrypoint`.

Le pod reçoit alors un second conteneur, `tools`. Les commandes de l'agent tournent **là**, jamais dans le conteneur du
serveur :

```
 conteneur neo (uid 10001)                       conteneur tools (uid 10002, sans aucune capacité)
 /data, clés des modèles, config           ───▶     neo-toolrunner + les commandes de l'agent
 serveur 127.0.0.1:9119                  socket     espaces de travail dans un emptyDir (2 Gi), /tmp (512 Mi)
                                  /run/neo/tools.sock
```

**Pourquoi ce n'est pas le même niveau de confinement que sur un VPS.** Les garanties de systemd sont reconstruites une à
une, mais le conteneur `tools` paie un prix que le mode par défaut n'a pas :

| Ce que fait le VPS | Ici |
|---|---|
| La socket n'est ouverte qu'au serveur (unité `.socket`) | Le démon vérifie l'uid de chaque pair (`SO_PEERCRED`, option `--peer-uid 10001`) : les commandes (uid 10002) et tout autre conteneur du pod sont refusés, même si les droits du fichier les laissaient passer. Sans cela, une commande pourrait appeler les outils **sans passer par les validations du serveur** |
| Un cgroup v2 par commande (mémoire, processus, CPU), délégué par `Delegate=yes` | Le runtime monte `/sys/fs/cgroup` en lecture seule : l'entrypoint le remonte en écriture, le confie à l'uid 10002, puis abandonne toutes ses capacités (`setpriv`, jeu borné vidé, `no_new_privs`) |
| Un espace de noms réseau vide par appel | Idem, et **obligatoire** : les commandes partagent le loopback du pod, donc le serveur (qui croit l'identité que le proxy lui transmet). Le réseau des commandes est donc `deny` (aucun accès) ou `allowlist` (`args: [--network-allow, api.example.com:443]` sur le conteneur), jamais `open`. Si le nœud refuse l'espace de noms, l'appel est refusé, pas lancé sans isolement |
| Pas de secret ni de `/data` visible des commandes | Conteneur à part : ni `/data`, ni le Secret `neo-llm`, ni le jeton du compte de service (désactivé) |

Le conteneur `tools` demande donc :

- l'espace de noms en **`pod-security.kubernetes.io/enforce: privileged`** (le composant le pose) : `CAP_SYS_ADMIN`
  pendant les premières millisecondes, `seccompProfile`/`appArmorProfile` à `Unconfined`, `allowPrivilegeEscalation: true`.
  À réserver à un espace de noms dédié ;
- des nœuds en **cgroup v2** (le cas par défaut depuis Kubernetes 1.25 sur les distributions récentes) et dont le noyau
  autorise les espaces de noms utilisateur non privilégiés. Ubuntu 24.04 les bride par AppArmor
  (`kernel.apparmor_restrict_unprivileged_userns`) : mettre ce réglage à 0 sur ces nœuds, sinon `shell_exec` est refusé
  (« fail closed ») ;
- un moteur qui ne les masque pas (gVisor et Kata ne conviennent pas tels quels : pas de cgroup délégué).

**Contrôler.** `kubectl -n neo logs deploy/neo -c tools` doit se limiter à des avertissements sur ce que
le nœud n'offre pas : « cgroup v2 is not mounted » ou « shell_exec and execute_code are disabled » signifie que le
confinement n'a pas pu être monté et que **les commandes sont refusées** (les outils de fichiers restent servis). Puis
demandez à l'agent d'exécuter `id` : `uid=10002`, réseau absent.

**Limites actuelles.** Les espaces de travail sont dans un `emptyDir` : ils disparaissent avec le pod (le dépôt de l'agent
sur `/data` reste). Le démon ne sert qu'un seul profil d'agent, sans les démons dédiés par profil du VPS. Les serveurs MCP
**stdio** sont l'objet de la section suivante. Comme pour le reste de ce dossier, **rien de ce chapitre n'a tourné sur un
vrai cluster** : seuls ont été exécutés le contrôle de l'uid du pair (test d'intégration et essai sur une vraie socket), la
validation des manifestes contre les schémas, et la syntaxe de l'entrypoint. Le remontage du cgroup, la création des espaces
de noms et l'admission Pod Security sont à vérifier sur votre cluster avant de lui confier quoi que ce soit.

## Serveurs MCP stdio

Les serveurs MCP **HTTP** (`url:` dans `mcp_servers`) fonctionnent sans rien de plus : le serveur les appelle lui-même. Un
serveur **stdio** est un programme local que le démon MCP (`neo-toolrunner --mcp`) lance et surveille. Le composant
`deploy/kubernetes/components/mcp` ajoute ce démon au pod, **avec ou sans** le composant `tools` :

1. dans la variante choisie, décommentez `components: [../components/mcp]` ;
2. dans `config.seed.yaml` (ou le `config.yaml` du volume, si le premier démarrage est passé), décommentez `mcp:`
   (`enabled: true`, `socket: /run/neo-mcp/mcp.sock`) et déclarez vos serveurs dans `mcp_servers:` ;
3. les secrets d'un serveur se référencent par `${NOM}` et se fournissent comme les clés des modèles : une ligne
   `NOM=valeur` dans `llm.env` (le Secret `neo-llm`) ;
4. `kubectl apply -k deploy/kubernetes/<variante>`.

```
 conteneur neo (uid 10001)                       conteneur mcp (uid 10003, sans aucune capacité)
 résout ${NOM}, demande les démarrages    ───▶     neo-toolrunner --mcp : un sous-cgroup par serveur
                                  /run/neo-mcp/mcp.sock                  les serveurs MCP (stdio)
 initContainer net-guard (NET_ADMIN, une fois) : règles pare-feu du pod visant l'uid 10003
```

Le démon MCP est un conteneur **distinct** de celui des outils, sous un autre uid : sa mémoire contient les secrets de chaque
serveur démarré, et les commandes de l'agent ne doivent pas pouvoir la lire. Ses garanties sont celles du VPS, reconstruites
comme pour les outils (vérification de l'uid du pair sur la socket, cgroup délégué puis abandon des capacités), plus une
chose que l'unité systemd faisait par `IPAddressDeny=` : **le garde réseau**. Les serveurs MCP ont besoin d'Internet (leurs
API), mais partagent le réseau du pod avec le serveur, qui croit l'identité que le proxy voisin lui transmet : sans garde, un
serveur MCP pourrait joindre `127.0.0.1:9119` et se faire passer pour n'importe quel utilisateur, ou atteindre l'API du
cluster, les autres services et les métadonnées du fournisseur. L'initContainer `net-guard` pose donc, une fois, des
règles `iptables` sur l'uid 10003 : refus du loopback, de `0.0.0.0`, des réseaux privés (10/8, 172.16/12, 192.168/16, CGNAT,
lien local dont `169.254.169.254`) et de leurs équivalents IPv6 ; Internet et les résolveurs DNS du pod restent ouverts.
Si les règles ne peuvent pas être posées (noyau sans `iptables`, `NET_ADMIN` refusé), **le pod reste en `Init`** :
jamais de serveur MCP sans garde. Ce n'est pas un filtrage de sortie par destination : pour n'admettre que certains hôtes,
ajoutez une `NetworkPolicy` d'egress.

**Les commandes des serveurs.** L'image embarque `node`, `npm`, `npx`, `uv`, `uvx` et `python3` (versions : arguments de
construction `NODE_VERSION` et `UV_VERSION`), et le composant lance le démon avec `--allow-launchers` : un serveur se déclare
tel quel, par exemple `command: npx` + `args: ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]`, ou `command: uvx` +
`args: ["mcp-server-fetch"]`. Ajoutez `allow_launchers: true` au bloc `mcp:` de `config.yaml` (le serveur applique aussi la
règle). Ces lanceurs téléchargent le paquet à chaque démarrage du pod (caches dans un `emptyDir` de 512 Mi) : le démon n'a
donc besoin que d'un accès sortant au registre, et un serveur dont vous voulez figer la version s'écrit `paquet@1.2.3`.
Un serveur qui a besoin d'autre chose (Go, Java...) demande une image dérivée (`FROM` la vôtre).

**Mêmes exigences que les outils** : espace de noms `privileged` (posé par le composant), nœuds en cgroup v2 ; en plus, un
noyau qui fournit `iptables` (nf_tables ou legacy) et le droit `NET_ADMIN` pour l'initContainer. **Contrôler** :
`kubectl -n neo logs deploy/neo -c mcp` ne doit pas dire « no MCP server can start (mcp_cgroup_failed) » ;
`-c net-guard` (initContainer, `--previous` n'est pas nécessaire) affiche les deux lignes « net-guard: … ». Même réserve que
plus haut : le garde et la vérification de l'uid ont été exécutés pour de vrai (règles posées dans un espace de noms réseau
jetable, connexions refusées pour l'uid 10003 et acceptées pour 10001), pas le démon MCP dans un conteneur.

## Harnais externes (Claude Code, Codex...)

Sans rien de plus, un harnais externe est lancé par le serveur, sous son uid, et seul un administrateur peut s'en servir. Le composant
`deploy/kubernetes/components/engine` ajoute au pod le démon `neo-toolrunner --engine` dans **son propre conteneur et son propre uid (10004)**,
distincts du serveur (10001), du démon d'outils (10002) et du démon MCP (10003), avec leurs volumes, leur sous-cgroup par tour et un garde réseau
(`net-guard-engine`, initContainer : ni le loopback du pod, ni les réseaux privés, ni les métadonnées du fournisseur ; Internet reste ouvert) :

1. dans la variante choisie, décommentez `components: [../components/engine]` ;
2. dans `config.yaml`, ajoutez `engines: {sandbox: true, socket: /run/neo-engine/engine.sock}` (et `allow_operators: true` pour les opérateurs) ;
3. **épinglez la version de la CLI** : l'initContainer `engine-cli` fait `npm install -g` de `ENGINE_NPM_PACKAGES` (défaut `@anthropic-ai/claude-code`,
   sans numéro : chaque démarrage du pod prend la dernière publiée) ; remplacez-le par `@anthropic-ai/claude-code@X.Y.Z` ;
4. pour donner un dossier à un harnais, ajoutez `--root nom:rw:/chemin` aux `args` du conteneur `engine` et montez-le en écriture pour l'uid 10004 ;
   sans racine, un harnais n'a qu'un espace privé par session.

Comme `tools` et `mcp`, le conteneur démarre en root avec `CAP_SYS_ADMIN` pour déléguer le cgroup, puis abandonne tout : le namespace passe en
`privileged`. **Non vérifié sur un cluster** (voir `docs/fr/contributing/security/threat-model-engine.md`, « Vérifications faites et non faites »).

## Haute disponibilité (PostgreSQL)

Par défaut le déploiement tourne avec **un seul pod** (`replicas: 1`, stratégie `Recreate`) : SQLite n'a qu'un écrivain.
Le composant `deploy/kubernetes/components/postgres-ha` passe la base sur PostgreSQL et fait tourner **deux pods**, un
actif et un standby qui prend le relais en quelques secondes :

1. créez le Secret `neo-postgres` (clé `url` : `postgres://…?sslmode=require`, modèle dans `secret.example.yaml`) ;
2. ajoutez `database: {url_env: NEO_DATABASE_URL}` à `config.seed.yaml` (ou au `config.yaml` du volume) ;
3. dans la variante choisie, ajoutez `../components/postgres-ha` à `components:`, puis `kubectl apply -k`.

Le volume de données passe en **ReadWriteMany** (StorageClass NFS, EFS, Azure Files...), les sondes suivent le rôle du
pod (seul l'actif est prêt) et un `PodDisruptionBudget` garde un pod pendant les maintenances. Préférez la variante
Ingress. Une installation existante se copie avec `neo db copy-to-postgres`. Détails, délais de bascule et limites :
[`high-availability.md`](../high-availability.md).

## Venir de Hermes-rust

Avant la version 1.0, les manifestes créaient l'espace de noms `hermes-rust` et les volumes `hermes-data` et
`hermes-tailscale-state`. Un volume ne change pas d'espace de noms : le composant `from-hermes` garde l'ancien espace et ses
volumes, et ne renomme que le reste.

1. **Sauvegarder** le volume `hermes-data` (instantané, ou `kubectl cp` de `/data`).
2. Dans le `kustomization.yaml` de votre variante :

   ```yaml
   namespace: hermes-rust
   components:
     - ../components/from-hermes
   ```

   Reprenez-y votre image et vos autres composants. `llm.env`, `tailscale.env` et `sso.env` ne changent pas : les noms
   `HERMES_*` sont toujours lus.
3. **Supprimer l'ancien déploiement**, sans les volumes, puis appliquer :

   ```bash
   kubectl -n hermes-rust delete deployment hermes-rust
   kubectl -n hermes-rust delete ingress,service hermes-rust --ignore-not-found   # mode Ingress
   kubectl apply -k deploy/kubernetes/tailscale     # ou ingress
   kubectl -n hermes-rust logs deploy/neo -c neo    # « renamed from hermes: … hermes.db is now … neo.db »
   ```

Ne supprimez jamais l'espace de noms `hermes-rust` : ses volumes partiraient avec lui. En mode Tailscale, l'appareil prend le
nom `neo`, donc une nouvelle adresse `https://neo.…ts.net` ; pour garder l'ancienne, laissez `TS_HOSTNAME: hermes-rust` dans
`tailscale/deployment-patch.yaml`.

Les manifestes produits ont été vérifiés avec `kustomize build` ; la reprise n'a pas été jouée sur un vrai cluster.
