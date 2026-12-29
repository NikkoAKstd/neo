# Kubernetes : fonctionnement et options

Cette page complète les deux modes d'installation sur Kubernetes : [accès par Tailscale](kubernetes-tailscale.md) et [connexion par SSO](kubernetes-sso.md). Commencez par l'un des deux.

| Je veux… | Section |
|---|---|
| comprendre ce qui tourne dans le pod | [Comment ça s'assemble](#comment-ça-sassemble) |
| changer un réglage, sauvegarder, redémarrer, utiliser la CLI | [Au quotidien](#au-quotidien) |
| passer par un proxy LiteLLM | [Proxy LiteLLM](#modèles-derrière-un-proxy-litellm) |
| donner à l'agent des fichiers et des commandes | [Activer les outils](#activer-les-outils) |
| lancer les commandes dans d'autres pods, un par profil ou par sous-agent | [Autres pods](kubernetes-tools-pods.md) |
| lancer des serveurs MCP locaux | [Serveurs MCP stdio](#serveurs-mcp-stdio) |
| utiliser Claude Code ou Codex comme moteur | [Harnais externes](#harnais-externes-claude-code-codex) |
| ne pas dépendre d'un seul pod | [Haute disponibilité](#haute-disponibilité-postgresql) |

Le déploiement est un chart [Helm](https://helm.sh), `deploy/helm/neo`, publié avec chaque version stable sous `oci://ghcr.io/nikkoakstd/charts/neo`. Ses réglages sont listés dans [`values.yaml`](../../../deploy/helm/neo/values.yaml) ; une installation par espace de noms.

> Ces options ont été essayées sur un cluster [K3s](https://k3s.io) à un nœud (Kubernetes 1.37), à une chose près : ce nœud n'avait pas de cgroup v2 utilisable, donc pas le confinement des commandes. Les commandes du conteneur `tools` sont essayées ailleurs, [à chaque version](../contributing/real-conditions.md). Chaque section dit ce qui a été vérifié.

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
  (`OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true`, posé par le chart). Le serveur le lit parce que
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

Faites un instantané du volume `neo-data` avec votre fournisseur de stockage, ou copiez `/data` avec `kubectl cp`. Avec les outils, les fichiers de l'agent sont sur un autre volume, `neo-tools-work` ([les fichiers de l'agent](#les-fichiers-de-lagent)).

### Ressources et réseau

- Demande : 0,1 cœur et 128 Mio. Limite : 512 Mio de mémoire pour le serveur, qui refuse de nouveaux tours vers 300 Mio.
- Le serveur doit joindre votre fournisseur de modèles ; `tailscale`, les serveurs de Tailscale ; `oauth2-proxy`, votre fournisseur d'identité. Une `NetworkPolicy` de sortie doit les laisser passer.

## Modèles derrière un proxy LiteLLM

Si les modèles passent par le proxy LiteLLM de votre entreprise, déclarez-le dans `config.yaml` (le bloc `providers:` ; pour le poser dès l'installation, passez votre fichier entier avec `--set-file config=config.yaml`) avec une **clé virtuelle** (`api_key_env`) ou, derrière un SSO, un **jeton de votre IdP** obtenu
par le flux OAuth « client credentials » (`oauth:`) : le serveur le demande, le renouvelle seul et ne le montre jamais.
Dans les deux cas le secret va dans le Secret des modèles (`neo-llm`) (`LITELLM_API_KEY` ou `LITELLM_CLIENT_SECRET`). Le pod doit pouvoir joindre
le proxy et le point d'accès de jetons de l'IdP (une `NetworkPolicy` d'egress doit les laisser passer). Détails et recettes
Okta, Entra ID, Keycloak : [config.md](../config.md), section `providers`.

## Activer les outils

Sans outils, l'agent ne fait que parler. Pour lui donner le shell, les fichiers, `execute_code` et `web_fetch`, mettez dans `values.yaml` :

```yaml
tools:
  enabled: true
```

puis autorisez les pods privilégiés dans l'espace de noms (`kubectl label namespace neo pod-security.kubernetes.io/enforce=privileged --overwrite`) et appliquez : `helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`. Sur un volume **déjà initialisé**, `config.yaml` n'est plus posé : ajoutez-y `tools: {enabled: true, socket: /run/neo/tools.sock}`, depuis l'interface web ou avec `kubectl exec`, puis redémarrez.

Les commandes se partagent 1 Gio de mémoire par défaut. Pour installer ou compiler des projets, ajoutez `resources: {requests: {cpu: 100m, memory: 512Mi}, limits: {memory: 4Gi}}` sous `tools` : [plus de mémoire pour les commandes](../administration/isolated-tools.md#plus-de-mémoire-pour-les-commandes).

Le pod reçoit alors un second conteneur, `tools`. Les commandes de l'agent tournent **là**, jamais dans le conteneur du
serveur :

```
 conteneur neo (uid 10001)                       conteneur tools (uid 10002, sans aucune capacité)
 /data, clés des modèles, config           ───▶     neo-toolrunner + les commandes de l'agent
 serveur 127.0.0.1:9119                  socket     espaces de travail sur leur volume (10 Gi), /tmp (512 Mi)
                                  /run/neo/tools.sock
```

**Pourquoi ce n'est pas le même niveau de confinement que sur un VPS.** Les garanties de systemd sont reconstruites une à
une, mais le conteneur `tools` paie un prix que le mode par défaut n'a pas :

| Ce que fait le VPS | Ici |
|---|---|
| La socket n'est ouverte qu'au serveur (unité `.socket`) | Le démon vérifie l'uid de chaque pair (`SO_PEERCRED`, option `--peer-uid 10001`) : les commandes (uid 10002) et tout autre conteneur du pod sont refusés, même si les droits du fichier les laissaient passer. Sans cela, une commande pourrait appeler les outils **sans passer par les validations du serveur** |
| Un cgroup v2 par commande (mémoire, processus, CPU), délégué par `Delegate=yes` | Le runtime monte `/sys/fs/cgroup` en lecture seule : l'entrypoint le remonte en écriture, le confie à l'uid 10002, puis abandonne toutes ses capacités (`setpriv`, jeu borné vidé, `no_new_privs`) |
| Un espace de noms réseau vide par appel | Idem, et **obligatoire** : les commandes partagent le loopback du pod, donc le serveur (qui croit l'identité que le proxy lui transmet). Le réseau des commandes est donc `deny` (aucun accès) ou `allowlist` (`tools.network: {mode: allowlist, allow: [api.example.com:443]}`), jamais `open`. Si le nœud refuse l'espace de noms, l'appel est refusé, pas lancé sans isolement |
| Pas de secret ni de `/data` visible des commandes | Conteneur à part : ni `/data`, ni le Secret `neo-llm`, ni le jeton du compte de service (désactivé) |

Le conteneur `tools` demande donc :

- l'espace de noms en **`pod-security.kubernetes.io/enforce: privileged`** (à poser par vous, voir plus haut) : `CAP_SYS_ADMIN`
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
demandez à l'agent d'exécuter `id` : `uid=65534(nobody)`, réseau absent : la commande tourne dans son propre espace de noms utilisateur, où son vrai uid (10002) n'a pas de nom.

**Limites actuelles.** Dans ce pod, un démon sert tous les profils ; [`tools.mode`](kubernetes-tools-pods.md) donne à chacun son pod, ou sort les commandes du pod de neo. Les serveurs MCP
**stdio** sont l'objet de la section suivante. **Essayé sur K3s** : les fichiers de l'agent gardés dans un pod neuf, après une mise à jour et après `helm uninstall`, le démarrage du conteneur et l'abandon
de ses droits, les outils de fichiers depuis une conversation, `/data` hors d'atteinte, l'admission Pod Security et le refus
des commandes sur un nœud sans cgroup v2. **Essayé [à chaque version](../contributing/real-conditions.md)** dans un cluster jetable (kind, sur Ubuntu) : une commande approuvée, dans son cgroup et sans réseau. Un cluster peut quand même la refuser : vérifiez le vôtre avec le test `id` ci-dessus. Jusqu'à la version 1.19.0, les commandes pouvaient rester refusées après un démarrage du pod (« Device or resource busy » dans les journaux de `tools`) : supprimez le pod, le suivant repart.

### Les fichiers de l'agent

Les fichiers et projets de l'agent sont sur leur propre volume, `neo-tools-work` (10 Gi) : ils restent quand le pod est remplacé, lors d'une mise à jour par exemple, et après `helm uninstall`. Pour choisir sa taille, dans `values.yaml` :

```yaml
tools:
  enabled: true
  workspace:
    size: 30Gi            # Mi, Gi ou Ti
    # className: rapide   # sinon storage.className, puis la classe par défaut du cluster
    # existingClaim: ...  # un volume que vous avez déjà
    # persistent: false   # un dossier temporaire, vidé avec le pod
```

- **La taille est aussi le quota des outils de fichiers**, pour chaque profil. Une commande peut écrire davantage : c'est alors le volume qui l'arrête, si votre stockage fait respecter les tailles. Le stockage par défaut de K3s (`local-path`) ne le fait **pas** : un projet peut remplir le disque du nœud. Surveillez-le avec `kubectl -n neo exec deploy/neo -c tools -- df -h /var/lib/neo-tools`.
- **Choisissez la taille à l'installation.** Agrandir ensuite demande une classe de stockage qui le permet (`allowVolumeExpansion`), sinon `helm upgrade` est refusé. `local-path` ne le permet pas ; comme il ne limite pas non plus la taille, ajoutez `existingClaim: neo-tools-work` à côté du nouveau `size` : le volume et ses fichiers restent, seul le quota change.
- **Mise à jour depuis la 1.21.1 ou avant** : ces fichiers étaient dans un dossier temporaire de 2 Gi. Poussez ou copiez ce qui compte avant la première mise à jour, le volume démarre vide.
- **Sauvegarde** : ce volume n'est pas dans les archives de `neo backup`. Faites-en un instantané, ou poussez les projets sur Git.
- **Avec deux pods** ([haute disponibilité](#haute-disponibilité-postgresql)), le dossier reste temporaire tant que vous ne désignez pas ici une classe de stockage ou un volume **ReadWriteMany** (`className` ou `existingClaim`).

## Serveurs MCP stdio

Les serveurs MCP **HTTP** (`url:` dans `mcp_servers`) marchent sans rien de plus : le serveur les appelle lui-même. Un serveur **stdio** est un programme local que le démon MCP (`neo-toolrunner --mcp`) lance et surveille. `mcp.enabled: true` ajoute ce démon au pod, **avec ou sans** les outils :

1. mettez `mcp: {enabled: true}` dans `values.yaml`, autorisez les pods privilégiés dans l'espace de noms, et appliquez (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`) ;
2. déclarez vos serveurs dans `mcp_servers:` de `config.yaml` (et, si le premier démarrage est passé, le bloc `mcp: {enabled: true, socket: /run/neo-mcp/mcp.sock, allow_launchers: true}`) ;
3. les secrets d'un serveur s'écrivent `${NOM}` et se fournissent comme les clés des modèles : une clé `NOM` dans le Secret `neo-llm`.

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
construction `NODE_VERSION` et `UV_VERSION`), et le chart lance le démon avec `--allow-launchers` : un serveur se déclare
tel quel, par exemple `command: npx` + `args: ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]`, ou `command: uvx` +
`args: ["mcp-server-fetch"]`. Ajoutez `allow_launchers: true` au bloc `mcp:` de `config.yaml` (le serveur applique aussi la
règle). Ces lanceurs téléchargent le paquet à chaque démarrage du pod (caches dans un `emptyDir` de 512 Mi) : le démon n'a
donc besoin que d'un accès sortant au registre, et un serveur dont vous voulez figer la version s'écrit `paquet@1.2.3`.
Un serveur qui a besoin d'autre chose (Go, Java...) demande une image dérivée (`FROM` la vôtre).

**Mêmes exigences que les outils** : espace de noms `privileged` (posé par vous), nœuds en cgroup v2 ; en plus, un
noyau qui fournit `iptables` (nf_tables ou legacy) et le droit `NET_ADMIN` pour l'initContainer. **Contrôler** :
`kubectl -n neo logs deploy/neo -c mcp` ne doit pas dire « no MCP server can start (mcp_cgroup_failed) » ;
`-c net-guard` (initContainer, `--previous` n'est pas nécessaire) affiche les deux lignes « net-guard: … ». **Essayé
sur K3s** : le démarrage du démon, et la garde (depuis l'uid 10003, le serveur, le proxy, les services du cluster, son API et
les métadonnées du fournisseur sont refusés). **Pas essayé** : l'exécution d'un serveur stdio, faute de cgroup v2 sur ce
nœud.

## Harnais externes (Claude Code, Codex...)

Sans rien de plus, un harnais externe est lancé par le serveur, sous son uid, et seul un administrateur peut s'en servir. `engine.enabled: true` ajoute au pod le démon `neo-toolrunner --engine` dans **son propre conteneur avec son propre uid (10004)**, distinct du serveur (10001), du démon d'outils (10002) et du démon MCP (10003), avec leurs volumes, leur sous-cgroup par tour et un garde réseau (`net-guard-engine`, initContainer : ni loopback du pod, ni réseaux privés, ni métadonnées du fournisseur ; Internet reste ouvert) :

1. mettez `engine: {enabled: true}` dans `values.yaml`, autorisez les pods privilégiés dans l'espace de noms, et appliquez (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`) ;
2. sur un volume initialisé, ajoutez `engines: {sandbox: true, socket: /run/neo-engine/engine.sock}` à `config.yaml` (et `allow_operators: true` pour les opérateurs) ;
3. **épinglez la version de la CLI** : `engine.npmPackages: "@anthropic-ai/claude-code@X.Y.Z"` (sans numéro, chaque démarrage du pod prend la dernière publiée).

Le chart ne propose pas de dossiers supplémentaires aux harnais : chaque session n'a que son espace privé. Comme `tools` et `mcp`, le conteneur démarre en root avec `CAP_SYS_ADMIN` pour déléguer le cgroup, puis abandonne tout. **Essayé sur K3s** : l'installation des paquets de la CLI, la garde et le démarrage du démon ; pas l'exécution d'un harnais, faute de cgroup v2 sur ce nœud (voir [le modèle de menaces des harnais](../contributing/security/threat-model-engine.md)).

## Haute disponibilité (PostgreSQL)

Par défaut le déploiement tourne avec **un seul pod** (`replicas: 1`, stratégie `Recreate`) : SQLite n'a qu'un écrivain.
`postgresHa.enabled: true` passe la base sur PostgreSQL et fait tourner **deux pods**, un
actif et un standby qui prend le relais en quelques secondes :

1. créez le Secret `neo-postgres` : `kubectl -n neo create secret generic neo-postgres --from-literal=url='postgres://…?sslmode=require'` ;
2. mettez `postgresHa: {enabled: true}` dans `values.yaml`, avec une StorageClass qui permet **ReadWriteMany** (`storage.className` : NFS, EFS, Azure Files...) ;
3. `helm install`. **Une installation existante** passe d'abord ses données sur un nouveau volume et dans PostgreSQL : [les étapes](../high-availability.md#sur-kubernetes).

Un seul pod est prêt, l'actif : c'est normal. Une mise à jour se termine par un passage de main que vous déclenchez
([mettre à jour](../high-availability.md#mettre-à-jour)). Préférez la variante Ingress. Essayé sur K3s avec PostgreSQL 16 :
installation, passage depuis SQLite, mise à jour, éviction et bascule. Détails, délais de bascule et limites :
[`high-availability.md`](../high-availability.md).
