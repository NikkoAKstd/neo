# Kubernetes : activer les outils

Commandes, fichiers et harnais externes dans le cluster. Dans un pod à part : [outils dans d'autres pods](kubernetes-tools-pods.md). Le reste : [options de Kubernetes](kubernetes-options.md).

Sans outils, l'agent ne fait que parler, chercher sur le web et lire des pages, avec une carte par site. Pour lui donner le shell, les fichiers, `execute_code` et les pages sans carte, mettez dans `values.yaml` :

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

**Limites actuelles.** Dans ce pod, un démon sert tous les profils ; [`tools.mode`](kubernetes-tools-pods.md) donne à chacun son pod, ou sort les commandes du pod de neo. Les serveurs MCP **stdio** ont [leur page](kubernetes-mcp.md).

**Essayé sur K3s** : les fichiers de l'agent gardés dans un pod neuf, après une mise à jour et après `helm uninstall`, le démarrage du conteneur et l'abandon
de ses droits, les outils de fichiers depuis une conversation, `/data` hors d'atteinte, l'admission Pod Security et le refus
des commandes sur un nœud sans cgroup v2.

**Essayé [à chaque version](../contributing/real-conditions.md)** dans un cluster jetable (kind, sur Ubuntu) : une commande approuvée, dans son cgroup et sans réseau. Un cluster peut quand même la refuser : vérifiez le vôtre avec le test `id` ci-dessus.

Jusqu'à la version 1.19.0, les commandes pouvaient rester refusées après un démarrage du pod (« Device or resource busy » dans les journaux de `tools`) : supprimez le pod, le suivant repart.

## Les fichiers de l'agent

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
- **Avec deux pods** ([haute disponibilité](kubernetes-options.md#haute-disponibilité-postgresql)), le dossier reste temporaire tant que vous ne désignez pas ici une classe de stockage ou un volume **ReadWriteMany** (`className` ou `existingClaim`).

## Harnais externes (Claude Code, Codex...)

Sans rien de plus, un harnais externe est lancé par le serveur, sous son uid, et seul un administrateur peut s'en servir. `engine.enabled: true` ajoute au pod le démon `neo-toolrunner --engine` dans **son propre conteneur avec son propre uid (10004)**, distinct du serveur (10001), du démon d'outils (10002) et du démon MCP (10003), avec leurs volumes, leur sous-cgroup par tour et un garde réseau (`net-guard-engine`, initContainer : ni loopback du pod, ni réseaux privés, ni métadonnées du fournisseur ; Internet reste ouvert) :

1. mettez `engine: {enabled: true}` dans `values.yaml`, autorisez les pods privilégiés dans l'espace de noms, et appliquez (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`) ;
2. sur un volume initialisé, ajoutez `engines: {sandbox: true, socket: /run/neo-engine/engine.sock}` à `config.yaml` (et `allow_operators: true` pour les opérateurs) ;
3. **épinglez la version de la CLI** : `engine.npmPackages: "@anthropic-ai/claude-code@X.Y.Z"` (sans numéro, chaque démarrage du pod prend la dernière publiée).

Le chart ne propose pas de dossiers supplémentaires aux harnais : chaque session n'a que son espace privé. Comme `tools` et `mcp`, le conteneur démarre en root avec `CAP_SYS_ADMIN` pour déléguer le cgroup, puis abandonne tout. **Essayé sur K3s** : l'installation des paquets de la CLI, la garde et le démarrage du démon ; pas l'exécution d'un harnais, faute de cgroup v2 sur ce nœud (voir [le modèle de menaces des harnais](../contributing/security/threat-model-engine.md)).
