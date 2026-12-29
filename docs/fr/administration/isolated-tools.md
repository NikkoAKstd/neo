# Les outils isolés de l'agent

L'agent ne lance jamais une commande depuis le serveur neo. Un programme séparé, le **démon d'outils** (`neo-toolrunner`), s'en charge sous un autre compte Linux, `neo-tools`. Il ne voit ni vos clés, ni vos conversations, ni la configuration.

L'[installateur](../installation/vps-linux.md) met tout cela en place. Cette page explique ce qu'il a fait et ce que vous pouvez régler.

## 1. Ce qu'un outil peut faire

| Outil | Ce qu'il fait | Carte d'approbation par défaut |
|---|---|---|
| lecture de fichiers, recherche | dans l'espace de travail de l'agent | non |
| `write_file`, `patch_file` | écrit dans cet espace | oui |
| `shell_exec` | lance une commande | oui |
| `execute_code` | lance un script Python, qui peut appeler d'autres outils | oui, avec le code en entier |
| `web_fetch` | lit une page publique | non |
| `web_search` | cherche sur le web | non |

Une *carte d'approbation* est la demande d'accord affichée avant l'action. Les règles se changent dans [`config.md`](../config/tools.md#tools--outils-isolés).

**Espace de travail** : un dossier par profil, partagé par toutes ses conversations. Supprimer une conversation ne supprime aucun fichier. Supprimer un profil supprime son dossier ; si cela échoue, le journal le dit (`tool workspace of deleted profile … not removed`).

**Limites** : neo limite la mémoire, les processus et le temps processeur de chaque commande. Par défaut, une commande reçoit la moitié de la mémoire du démon d'outils, et jamais moins de 256 Mio, 64 processus et un cœur. Le service installé sur un VPS a 400 Mio, 320 tâches et un cœur et demi, donc une commande y a 256 Mio : [donnez-lui davantage](#plus-de-mémoire-pour-les-commandes) pour installer ou compiler un projet. Les outils de fichiers ont un quota de 200 Mio par espace de travail.

Pour changer ce quota, modifiez la valeur `--quota-bytes` du service (elle n'est **pas** dans `config.yaml`) :

```bash
systemctl cat neo-tools          # copiez la ligne ExecStart= complète
sudo systemctl edit neo-tools    # sous [Service] : une ligne « ExecStart= » vide, puis la ligne complète modifiée
sudo systemctl restart neo-tools
```

Gardez les options `--roots-file` et `--network-file` de la ligne d'origine : sans elles, les dossiers ouverts et la limite réseau ne sont plus lus.

### Plus de mémoire pour les commandes

`npm install` avec des modules natifs, `next build` ou `cargo build` demandent plus de 256 Mio. La commande est alors tuée, et sa sortie dit `the memory limit (256 MiB) was exceeded`. Une limite de processus trop basse se voit à `the process limit (64) was reached`.

**D'abord, donnez de la mémoire au démon d'outils.** Chaque commande en reçoit alors la moitié, sans autre réglage :

| Installation | Ce qu'il faut changer |
|---|---|
| Serveur Linux | `sudo systemctl edit neo-tools` (exemple ci-dessous), puis `sudo systemctl restart neo-tools`. Avec un démon par profil : `neo-tools@.service`, puis redémarrez les démons |
| Kubernetes | `tools.resources.limits.memory: 4Gi` dans `values.yaml`, puis `helm upgrade` |
| Sandbox Docker | rien : les commandes se partagent les trois quarts de la mémoire du sandbox |

```ini
[Service]
MemoryHigh=4G
MemoryMax=4400M
TasksMax=2048
CPUQuota=300%
```

Laissez au moins 1 Go au serveur et au système. Cet exemple est aussi dans l'archive, `deploy/neo-tools.service.d/limits.conf.example`.

**Ensuite, seulement si la moitié ne vous convient pas**, choisissez les limites d'une commande dans `config.yaml` ou dans Réglages › Configuration, et redémarrez le serveur :

```yaml
tools:
  limits:
    memory_mb: 3072     # Mio ; 0 : automatique
    processes: 512
    cpu_percent: 200    # deux cœurs
```

Une commande n'a jamais plus de mémoire que le démon : relever `memory_mb` seul ne change rien sur un VPS dont le service a toujours 400 Mio. Ces limites valent pour `shell_exec`, `execute_code`, `cli_run` et les processus d'arrière-plan. L'agent ne peut pas les changer.

Regardez aussi le disque : le `node_modules` d'un projet pèse souvent plusieurs centaines de Mio ([le disque des outils](#2-le-disque-des-outils)). Une commande s'arrête après `tools.shell.timeout_s` (300 s au plus) : une longue installation passe mieux en [processus d'arrière-plan](../config/tools.md#tools--outils-isolés).

## 2. Le disque des outils

Le quota ne compte que les outils de fichiers : une commande peut écrire davantage. Tout ce que le démon écrit durablement est donc sur un disque de **taille fixe**, monté sur `/var/lib/neo-tools`. Plein, il gêne l'agent, pas le serveur. Le service refuse de démarrer si le montage manque.

L'installateur le crée (2 Go, `--tools-disk-size` pour une autre taille). À la main :

```bash
sudo fallocate -l 2G /var/lib/neo-tools.img
sudo chmod 0600 /var/lib/neo-tools.img
sudo mkfs.ext4 -q -m 0 /var/lib/neo-tools.img
sudo install -d -m 0700 /var/lib/neo-tools
echo '/var/lib/neo-tools.img /var/lib/neo-tools ext4 loop,nodev,nosuid 0 2' | sudo tee -a /etc/fstab
sudo systemctl daemon-reload && sudo mount /var/lib/neo-tools
sudo chown neo-tools: /var/lib/neo-tools && sudo chmod 0700 /var/lib/neo-tools
```

`findmnt /var/lib/neo-tools` doit montrer l'image, y compris après un redémarrage de la machine.

**Le montage échoue ?** Certains serveurs sont eux-mêmes des conteneurs (LXC, OpenVZ) et n'ont pas de périphérique *loop*. Montez alors une petite partition ou un volume dédié au même endroit, avec la même ligne dans `/etc/fstab`. Sinon : `sudo modprobe loop`, puis `sudo dmesg | tail`.

### Les dossiers des agents sous /home

Par défaut, les agents travaillent dans `/var/lib/neo-tools`. Ils peuvent avoir à la place un dossier personnel, comme un utilisateur humain :

```bash
sudo apt-get install bindfs
sudo ./install.sh update --agent-homes VOTRE_UTILISATEUR
sudo systemctl restart neo-tools
```

| Dossier | Agent |
|---|---|
| `/home/neo` | l'agent `neo` (celui par défaut, compte `neo-tools`) |
| `/home/neo-p-NOM` | l'agent `NOM`, quand il a son propre démon ([§ 6](#6-un-compte-par-agent)) |

- Les fichiers restent sur le disque des outils : rien n'est copié ni déplacé, et la limite de taille reste.
- Chaque démon ne voit que son propre dossier de `/home`.
- `VOTRE_UTILISATEUR` lit ces dossiers, **en lecture seule** : c'est une vue `bindfs`, qui ne change aucun droit sur les fichiers. Pour modifier un fichier, copiez-le, ou passez par `sudo` sous `/var/lib/neo-tools`.
- Un dossier de `/home` qui existe déjà et n'est pas vide est refusé.
- `sudo ./install.sh update --no-agent-homes` revient en arrière ; aucun fichier n'est supprimé.

Les mises à jour conservent le réglage.

## 3. DNS des outils

Les outils accèdent à Internet, mais pas à votre réseau privé. Le service refuse :

- la machine elle-même (`127.0.0.0/8`, `::1`), donc le port du serveur neo ;
- les réseaux privés (`10/8`, `172.16/12`, `192.168/16`, `fc00::/7`) ;
- le lien local (`169.254/16`, `fe80::/10`), donc les métadonnées du fournisseur de cloud ;
- votre tailnet (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`).

Seule exception : le résolveur local de systemd (`127.0.0.53` et `127.0.0.54`).

Conséquence : si `/etc/resolv.conf` désigne un résolveur DNS **privé**, les outils ne résolvent plus aucun nom. Pour le savoir, depuis le dossier de l'archive (`~/neo`) :

```bash
sudo scripts/diagnose-vps.sh      # section « DNS des outils »
```

Si un résolveur est signalé, deux solutions :

1. **De préférence**, passez par `systemd-resolved` ou par un résolveur public : il n'y a alors rien à ouvrir.
2. Sinon, ouvrez cette seule adresse : `sudo ./install.sh install --allow-resolvers`. L'ouverture vaut aussi pour les serveurs MCP. C'est le cas de MagicDNS (`100.100.100.100`), quand Tailscale écrit lui-même `/etc/resolv.conf`.

À la main, l'équivalent est une ligne `IPAddressAllow=<adresse>/32` ajoutée par `sudo systemctl edit neo-tools`.

**Ce que l'installateur refuse d'ouvrir** : une adresse de la machine elle-même (`127.0.0.1` d'un `unbound` ou `dnsmasq` local), car elle donnerait accès au serveur neo. **Ce qu'il n'ouvre qu'après confirmation** : un autre appareil du tailnet et `169.254.x`. N'ouvrez pas `169.254.169.254` sans y réfléchir : sur certains clouds, cette adresse donne aussi les identifiants de la machine.

## 4. Recherche web et tâches planifiées

Ces réglages se font dans `/var/lib/neo/config.yaml`, puis `sudo systemctl restart neo`.

**Recherche web.** `web_fetch` marche dès que les outils sont actifs. `web_search` demande un fournisseur et, le plus souvent, sa clé :

```yaml
web:
  search:
    provider: tavily               # ou brave, exa, searxng, duckduckgo
    api_key_env: TAVILY_API_KEY    # le NOM de la variable, jamais la clé
```

La clé va dans `/var/lib/neo/.env` (compte `neo`, mode `0600`). Pour l'ajouter sans la laisser dans l'historique du terminal :

```bash
read -rs -p 'TAVILY_API_KEY: ' K; printf 'TAVILY_API_KEY=%s\n' "$K" | sudo -u neo sh -c 'umask 077; cat >> /var/lib/neo/.env'; unset K
```

**Tâches planifiées.** Elles ne partent seules que si le planificateur est actif :

```yaml
cron:
  enabled: true
  approval_timeout_s: 1800   # attente d'une approbation avant refus
  retention_days: 30         # durée de garde des exécutions terminées
```

Une tâche qui demande une approbation occupe la file des tâches planifiées jusqu'à votre réponse ou l'expiration du délai. Les conversations, elles, continuent.

**Sous-agents.** `delegation.max_children` fixe leur nombre en parallèle (1 à 5, 3 par défaut).

## 5. Vérifier et suivre

```bash
systemctl status neo neo-tools          # état et mémoire
journalctl -u neo-tools -n 50           # journal du démon
sudo scripts/verify-isolation.sh        # depuis ~/neo
```

- « shell_exec is disabled » dans le journal : le noyau (5.14 au moins) ou la délégation de cgroup manque. Les outils de fichiers marchent, pas les commandes.
- « execute_code is unavailable » : installez `python3`, puis `sudo systemctl restart neo-tools`.
- Échec au démarrage sur `TemporaryFileSystem=/dev/shm` : votre version de systemd refuse cette ligne. Dans `sudo systemctl edit neo-tools`, sous `[Service]`, remettez `TemporaryFileSystem=` à vide puis recopiez la ligne d'origine sans `/dev/shm`, et ajoutez `InaccessiblePaths=/dev/shm`. Relancez ensuite la vérification.

## 6. Un compte par agent

Sur un serveur Linux, chaque agent a son propre démon d'outils, sous son propre compte Linux (`neo-p-<nom>`) : le noyau empêche un agent de lire les fichiers d'un autre. L'agent `neo` (profil `default`) garde le compte `neo-tools`. Un nouvel agent reçoit son compte à sa première utilisation d'un outil.

**Mise à jour d'une installation à démon unique.** `install.sh update` fait le changement une fois, neo arrêté un instant :

- il crée un compte pour chaque agent existant ;
- il déplace les dossiers de chacun (son espace, les espaces partagés dont il est propriétaire, ses sessions de code) de `/var/lib/neo-tools/workspaces` vers `/var/lib/neo-tools/profiles/<nom>` ; rien n'est supprimé ;
- il ajoute `tools.profile_socket` et `tools.provisioner_socket` à `config.yaml` (copie gardée : `config.yaml.bak-accounts`).

Le démon unique reste, avec un avertissement, si le nom d'un agent dépasse 20 caractères ou si `config.yaml` écrit `tools:` sur une seule ligne.

```bash
sudo ./install.sh update --single-tools-daemon   # garder un seul démon (installation pas encore séparée)
sudo neo-provision-profile --list
sudo neo-provision-profile --remove recherche    # retire le compte ET ses fichiers
```

**Ce que cela coûte.**

- Chaque démon actif a ses propres plafonds (400 Mo de mémoire au plus) et ne s'arrête pas quand il est inactif.
- Le nom d'un agent est limité à 20 caractères, et 32 agents au plus peuvent avoir un compte.
- Un dossier de l'hôte ouvert avec `--tools-root` ne l'est qu'à `neo-tools`. Pour l'ouvrir à un agent : `sudo setfacl -R -m u:neo-p-<nom>:rwX <dossier>` et `sudo setfacl -R -d -m u:neo-p-<nom>:rwX <dossier>`, puis un drop-in de `neo-tools@.service` comme pour `neo-tools`.
- Un service root (`neo-provisioner`) crée les comptes à la demande du serveur ; ses garde-fous et son risque restant sont dans le [modèle de menace](../contributing/security/threat-model-provisioner.md).

## 7. Risques à connaître

- **Internet reste ouvert par défaut.** Ce qu'un outil peut lire peut partir vers un site public, y compris dans l'adresse d'une page lue par `web_fetch`, qui ne demande pas d'accord. Pour limiter les commandes : [Réseau et paquets](network-and-packages.md).
- **Une commande que vous approuvez a les droits du démon.** Avec un démon unique (`--single-tools-daemon`, ou une installation pas encore séparée), une commande hostile peut lire les espaces des autres profils ou arrêter le démon. Les plafonds du service protègent le serveur neo.
- **Une autorisation permanente vaut aussi pour les tâches planifiées**, donc sans personne devant l'écran. Ne mettez dans `tools.allow.always` que des actions exactes que vous acceptez dans ce cas.
- **Le fournisseur de recherche voit vos requêtes.**

**Le chemin complet de l'espace de travail** (`/var/lib/neo-tools/…`) n'est pas un secret : une commande le voit, par exemple avec `pwd`. L'agent a pour consigne d'utiliser des chemins relatifs. S'il écrit quand même `cd <son propre dossier> && npm test`, neo retire ce début inutile avant de vous demander votre accord : la carte montre `npm test`, et une autorisation déjà donnée pour `npm test` s'applique.

Analyse complète : [modèle de menace des outils](../contributing/security/threat-model-tools.md) et [du web, du code et des tâches planifiées](../contributing/security/threat-model-web-code-cron.md).
