# Dépannage

Cherchez votre symptôme par endroit : [le serveur](#le-serveur-ne-démarre-pas), [la connexion](#linterface-web), [les outils](#les-outils-de-lagent), [le web et MCP](#web-code-et-mcp), [le terminal](#le-terminal), [un harnais externe](#un-harnais-externe-claude-code-consomme-trop-de-mémoire-ou-de-cpu).

Les commandes `systemctl` et `journalctl` valent pour un [serveur Linux](installation/vps-linux.md). Sur Kubernetes, les journaux se lisent avec `kubectl -n neo logs deploy/neo -c neo` ; dans Docker Sandboxes, avec `sbx exec -u root neo neo-sandbox logs`.

## Par où commencer

```bash
neo doctor                          # dossier, configuration, base, clé du modèle
neo doctor --live                   # se sert de chaque compte une fois : lequel ne répond plus ?
neo config validate                 # config.yaml se charge-t-il ?
journalctl -u neo -n 50 --no-pager  # journal du serveur
```

## Le serveur ne démarre pas

| Symptôme | Cause | Que faire |
|---|---|---|
| `Address already in use` | un autre programme occupe le port 9119 | `sudo lsof -i :9119` pour le trouver, ou changez `server.listen` (ex. `127.0.0.1:9120`) |
| `unknown field` | clé inconnue dans `config.yaml` | `neo config validate` nomme la clé ; voir [clés refusées](config.md#clés-obsolètes--refusées) |
| `Permission denied` sur `/var/lib/neo` | mauvais propriétaire | `sudo chown -R neo: /var/lib/neo && sudo chmod 700 /var/lib/neo` |
| L'installation s'arrête sur `/etc/sysusers.d/neo.conf: No such file or directory` | version 1.19.0 ou antérieure sur un Ubuntu récent, qui n'a plus ce dossier | `sudo mkdir -p /etc/sysusers.d`, puis réinstallez |
| Le modèle ne répond pas, clé absente | la variable nommée par `api_key_env` manque | ajoutez-la à `.env` (par défaut `OPEN_ROUTER_KEY=…`), puis redémarrez |
| `neo config set llm.base_url …` ne change rien | à son premier démarrage, le serveur fait de `llm:` un provider nommé | réglez `providers.<nom>.base_url`, `<nom>` étant la valeur de `default_provider` (`openrouter` si vous n'avez rien changé), puis redémarrez |
| `the database must be upgraded and could not be copied first` | pas de place pour la copie faite avant une mise à jour | libérez de la place (la taille de `neo.db`), puis redémarrez ; voir [revenir en arrière](migration.md#revenir-en-arrière) |
| La base est refusée après un retour à une ancienne version | elle a été convertie par une version plus récente | [revenir en arrière](migration.md#revenir-en-arrière) |

## L'interface web

| Symptôme | Cause | Que faire |
|---|---|---|
| « Accès refusé » | votre login n'est pas autorisé | ajoutez-le à `auth.allowed_logins`, puis `sudo systemctl restart neo` |
| `http://127.0.0.1:9119` refuse l'accès | normal : sans Tailscale ni SSO, neo ne sait pas qui vous êtes | ouvrez l'adresse donnée par `tailscale serve status` |
| La page ne s'ouvre pas | `tailscale serve` n'est pas actif | `tailscale serve --bg 9119` (jamais `funnel`) |
| Page blanche ou 404 | l'interface n'est pas installée | relancez `neo update --force`, ou `install.sh update --web-dir <dossier>` |
| Enregistrer une clé répond « the vault key file … cannot be opened » | `vault.key_file` désigne un fichier absent, un lien, ou que le compte du serveur ne peut pas lire | le message donne le fichier et la raison : remettez-y votre clé, propriété de ce compte (`neo` avec systemd), en mode 0600, puis redémarrez. Ne créez une nouvelle clé (`openssl rand -base64 32`) que si vous n'avez jamais rien enregistré dans le coffre : une nouvelle clé n'ouvre pas un coffre existant |

## Les outils de l'agent

| Symptôme | Cause | Que faire |
|---|---|---|
| `the tool daemon did not answer in time` | le service des outils ne démarre pas, souvent parce que son disque n'est pas monté | `findmnt /var/lib/neo-tools`, `sudo mount /var/lib/neo-tools`, `journalctl -u neo-tools -n 20` |
| `shell_exec is disabled` ; les fichiers marchent | noyau antérieur à 5.14, ou délégation de cgroup absente | `sudo scripts/diagnose-vps.sh` ; mettez le noyau à jour |
| `npm install` ou une compilation est tuée ; `the memory limit (256 MiB) was exceeded` | la limite que neo pose sur chaque commande | [plus de mémoire pour les commandes](administration/isolated-tools.md#plus-de-mémoire-pour-les-commandes) |
| Une écriture échoue, disque plein | l'espace des outils est limité | `df -h /var/lib/neo-tools` ; supprimez des fichiers, ou demandez à l'agent de le faire |
| Aucun nom de domaine ne se résout | résolveur DNS privé | [DNS des outils](administration/isolated-tools.md#3-dns-des-outils) |
| L'agent ne trouve rien dans un PDF | pages scannées, donc sans texte | [passez-le à la reconnaissance de caractères](documents.md#si-lagent-ne-trouve-pas) |
| Une commande n'a pas de réseau | `tools.network` la limite | [réseau et paquets](administration/network-and-packages.md) |

## Web, code et MCP

| Symptôme | Cause | Que faire |
|---|---|---|
| `web_search` n'est pas proposé | aucun fournisseur utilisable | ajoutez la clé (`TAVILY_API_KEY` par défaut) à `.env`, ou choisissez un autre [fournisseur](config/web-and-screen.md#web--outils-web) |
| `web_fetch` n'est pas proposé | `tools.enabled` vaut `true` mais le démon ne répond pas | démarrez le démon, ou mettez `tools.enabled: false` (sur un Mac, où il n'existe pas) |
| Dans le terminal, l'agent dit qu'il n'a ni fichiers ni commandes | il n'y a pas de démon d'outils, et neo ne se sert pas de votre machine sans qu'on le lui demande | `neo --tools local` : [ce que ce mode protège ou non](cli.md#outils-sur-votre-machine---tools-local) |
| `neo --tools local` : `execute_code` n'est pas proposé | aucun `python3` trouvé ; sur un Mac, celui qu'Apple montre ne fait que proposer d'installer ses outils de développement | `xcode-select --install`, ou `brew install python`, puis une nouvelle conversation |
| `web_fetch` demande pour chaque site | il n'y a pas de démon d'outils | [pourquoi, et comment être moins interrogé](config/web-and-screen.md#web--outils-web) |
| Mode Code : « Un réglage manque sur le serveur », ou « cannot start /bin/sh with the network isolation the policy requires » | le service des outils n'a pas le droit de couper le git de neo du réseau | [Autoriser l'isolement](#le-mode-code-ne-peut-pas-isoler-ses-commandes) |
| `tar: … Cannot open: Function not implemented` | le `tar` d'Ubuntu 26.04 a besoin de l'appel système `openat2`, que la protection du service des outils (`RestrictSUIDSGID=`) refuse | mode Code : mettez neo à jour, il n'utilise plus `tar`. Commandes de l'agent : `python3 -m tarfile -e archive.tar dossier` fait le même travail |
| « the installer failed: tar: … » en mettant à jour depuis les réglages | version 1.14 ou plus ancienne : le serveur n'a pas le droit de s'installer lui-même | lancez `neo update` dans un terminal, puis [activez le bouton](installation/vps-linux.md#depuis-les-réglages) |
| `execute_code is unavailable` | Python absent | `sudo apt install python3`, puis `sudo systemctl restart neo-tools` |
| `MCP server unavailable` | variable absente, ou le programme ne démarre pas | `journalctl -u neo-mcp -n 50` ; `sudo systemctl enable --now neo-mcp.socket` |
| Un outil MCP n'apparaît pas | conversation ouverte avant le changement | ouvrez une nouvelle conversation |
| Certificat refusé (`UnknownIssuer`) | certificat auto-signé, ou proxy d'entreprise qui déchiffre le trafic | ajoutez l'autorité au système (`/usr/local/share/ca-certificates/`, puis `sudo update-ca-certificates`) et redémarrez ; ou `SSL_CERT_FILE=/chemin/ca.pem` dans l'environnement du service |

### Le mode Code ne peut pas isoler ses commandes

Neo déballe le dépôt avec un git **sans réseau**, ce qui demande au démon d'outils de créer un espace de noms. L'installateur l'autorise ; un serveur installé avant la version 1.6.0, ou avec `--tools-namespaces deny`, l'interdit. Le panneau Git a le même besoin.

Depuis le dossier de l'archive (`~/neo`) :

```bash
sudo ./install.sh update --tools-namespaces allow
```

Puis touchez **Revérifier** à l'accueil du mode Code, ou **Réessayer** dans la session. La mise à jour redémarre neo : les commandes en cours sont coupées.

**Ce que cela coûte** : les commandes de l'agent peuvent à leur tour créer des espaces de noms, une partie du noyau où des failles sont régulièrement trouvées. Leur accès au réseau ne change pas. Pour vous passer du mode Code et garder l'interdiction : `--tools-namespaces deny`, qui est conservé aux mises à jour.

Si l'erreur demeure, le noyau ou le conteneur les interdit aussi. `sudo scripts/diagnose-vps.sh` dit lequel, à la section « Isolement des commandes ». Sur Debian : `sudo sysctl kernel.unprivileged_userns_clone` doit valoir `1`.

## Le terminal

| Symptôme | Cause | Que faire |
|---|---|---|
| `neo: command not found` | le dossier d'installation n'est pas dans le `PATH` | `export PATH="$HOME/.local/bin:$PATH"` ([poste local](installation/local.md)) |
| `neo` lance une pluie de code | un autre programme porte ce nom | `command -v neo` ; le nôtre est `/usr/local/bin/neo` ou `~/.local/bin/neo` |
| Les conversations du terminal n'apparaissent pas dans le navigateur | deux dossiers de données différents | vérifiez que `NEO_HOME` est le même |
| Une approbation est refusée d'office | l'entrée n'est pas un terminal | lancez la commande dans un terminal, ou `--yolo` si vous acceptez qu'il n'y ait pas de question |

## Tout contrôler sur un serveur Linux

Depuis le dossier de l'archive ([comment l'obtenir](installation/vps-linux.md#vérifier-que-ça-marche)) :

```bash
systemctl status neo neo-tools neo-mcp --no-pager
curl -s http://127.0.0.1:9119/api/status
df -h /var/lib/neo /var/lib/neo-tools
sudo ./install.sh check
sudo scripts/diagnose-vps.sh            # ce que la machine offre ou non
sudo scripts/verify-isolation.sh        # l'isolation des outils
```

## Toujours bloqué ?

Ouvrez une [issue](https://github.com/NikkoAKstd/neo/issues) avec la version (`neo version`), les journaux utiles et la sortie de `diagnose-vps.sh`. **Retirez d'abord** les clés, les noms et les adresses.

## Un harnais externe (Claude Code…) consomme trop de mémoire ou de CPU

Le serveur lance les harnais comme des processus fils, dans la même unité systemd : leur mémoire compte dans `MemoryMax` du service. Par défaut :

- **un seul harnais à la fois** : les tours suivants attendent leur place ;
- **priorité basse** (`nice 10`) pour ne pas affamer le serveur ;
- **tas Node plafonné à 256 Mo** (`NODE_OPTIONS=--max-old-space-size=256`).

Ces valeurs se règlent par harnais dans Réglages › Système › « Harnais externes : compte » › **Ressources allouées** (mémoire du tas Node, priorité `nice`, durée maximale d'un tour), ou dans `config.yaml` :

```yaml
providers:
  claude-code:
    limits: { memory_mb: 384, nice: 10, timeout_secs: 900 }
```

Un `NODE_OPTIONS` défini dans `env` du provider l'emporte sur `memory_mb`. Si le VPS reste juste, utilisez un modèle natif pour les tâches courantes et réservez le harnais aux tâches de code.

## Installer un harnais depuis l'interface

Dans le même panneau, le bouton **Installer (npm)** (ou **Mettre à jour**) installe la CLI dans `<dossier de données>/engines/<type>/` (`npm install --prefix`, sans droits root ni modification du système) ; Kimi, absent de npm, est installé dans un venv Python depuis son dépôt GitHub. Il faut `npm` (ou `python3` et `git`) dans le `PATH` du service.

Quand `command` est vide ou porte le nom par défaut (`claude`…), le serveur utilise cette copie ; un chemin explicite l'emporte toujours. Le processus du harnais reçoit ce dossier en tête de son `PATH` : ses propres commandes (`which claude`) trouvent la CLI.

Les outils de l'agent natif (`shell`…) tournent, eux, dans le démon d'outils, un autre processus qui ne voit pas le dossier de données : la CLI n'y est pas dans le `PATH`, voulu (le harnais, lui, est lancé par le serveur).

Supprimer un harnais efface son jeton du coffre ; supprimer le **dernier** harnais d'un type retire aussi `engines/<type>/` (un programme installé hors de Neo, dans le `PATH` ou à un chemin explicite, n'est jamais touché).
