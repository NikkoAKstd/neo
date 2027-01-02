# Serveurs MCP sur le serveur

**MCP** (*Model Context Protocol*) est un standard pour donner de nouveaux outils à un agent : GitHub, une base de données, un calendrier… Il y a deux sortes de serveurs MCP :

- **HTTP** : un service distant, avec une adresse `https://`. Rien à installer. **À préférer.**
- **stdio** : un programme local, que neo lance et surveille. Il tourne dans un service séparé, `neo-mcp`, sous son propre compte.

Le plus simple pour en ajouter un : **Réglages › MCP** dans l'interface. Cette page décrit le réglage à la main et ce qu'il faut savoir du service. L'usage au quotidien est dans [Skills, MCP et mémoire](../skills.md#2-mcp--model-context-protocol).

## 1. Activer MCP

Dans `/var/lib/neo/config.yaml` :

```yaml
mcp:
  enabled: true
mcp_servers:
  github:                       # HTTP
    url: https://api.githubcopilot.com/mcp/
    headers: { Authorization: "Bearer ${GITHUB_TOKEN}" }
  time:                         # stdio
    command: /usr/local/bin/mcp-server-time
    args: ["--local-timezone", "Europe/Paris"]
    env: { LOG_LEVEL: info }
    require_approval: false     # seulement pour un serveur qui ne fait que lire
```

Puis `sudo systemctl restart neo`. Le service `neo-mcp` est déjà posé par l'installateur ; il démarre au premier besoin.

- `url` : `https` seulement, sans redirection.
- `command` : le chemin **absolu** d'un programme.
- Toutes les clés : [`config.md`](../config/mcp.md#mcp_servers--définition-des-serveurs-mcp).

## 2. Les secrets

Un secret ne va jamais dans `config.yaml`. Écrivez `${NOM}`, et mettez la valeur dans `/var/lib/neo/.env` :

```bash
read -rs -p 'GITHUB_TOKEN: ' T; printf 'GITHUB_TOKEN=%s\n' "$T" | sudo -u neo sh -c 'umask 077; cat >> /var/lib/neo/.env'; unset T
```

Passez toujours par `env:` ou `headers:`. Un jeton écrit dans `args` ou dans l'adresse s'afficherait en clair dans l'interface. Si la variable manque, seul ce serveur est indisponible (`environment variable GITHUB_TOKEN is not set`).

## 3. Installer un serveur stdio

Installez le programme une fois, puis donnez son chemin :

```bash
sudo npm i -g <paquet>
command -v <commande>       # le chemin à mettre dans `command`
```

`npx`, `uvx`, `pipx`, `bunx`, `pnpm` et `pnpx` sont refusés par défaut : ils téléchargent du code à chaque démarrage. Deux exceptions possibles :

- **un paquet npm à version fixe** (`npx -y paquet@1.2.3`), ajouté par *Réglages › MCP › Ajouter un serveur npm* ;
- **tous les lanceurs**, si vous acceptez le risque : `sudo ./install.sh install --mcp-allow-launchers` **et** `mcp.allow_launchers: true`.

Ce que voit un serveur stdio : `PATH`, `LANG`, `HOME` (`/var/lib/neo-mcp/servers/<nom>`), `TMPDIR` (`$HOME/tmp`) et ses propres `env`. Il ne voit ni les données de neo, ni les espaces de travail, ni votre réseau privé, ni [les autres serveurs](#8-isolation-entre-serveurs).

Deux limites peuvent gêner certains programmes : `/proc/cpuinfo` et `/proc/meminfo` sont masqués (sous Node, `os.cpus()` est vide), et `os.networkInterfaces()` échoue.

## 4. DNS

Le service a le même pare-feu que les outils. Si votre résolveur DNS est privé, `sudo ./install.sh install --allow-resolvers` l'ouvre pour les deux. Une ouverture faite à la main pour `neo-tools` doit être refaite pour `neo-mcp`. Voir [DNS des outils](isolated-tools.md#3-dns-des-outils).

## 5. Mémoire

Deux serveurs stdio tournent en même temps au plus, avec 128 Mo chacun (`mcp.max_live`, `mcp.memory_max_mb`). Un serveur inactif est arrêté au bout de cinq minutes.

Les plafonds de `neo`, `neo-tools` et `neo-mcp` font ensemble un peu plus de 1 Go. Sur un petit serveur qui manque de mémoire :

1. préférez les serveurs HTTP ;
2. sinon, mettez `mcp.max_live: 1` dans `config.yaml` et `--max-live 1` dans la ligne `ExecStart=` du service (`sudo systemctl edit neo-mcp`).

Si vous utilisez aussi `--mcp-allow-launchers`, mettez les deux options dans **un seul** réglage systemd (`--max-live 1 --allow-launchers`) : deux réglages qui redéfinissent `ExecStart=` ne s'additionnent pas.

## 6. Prise en compte

- Un serveur ajouté ou modifié : *Réglages › MCP*, puis une **nouvelle** conversation ; ou `sudo systemctl restart neo`.
- Un réglage `mcp.*` : redémarrage nécessaire.

- Un droit retiré (serveur ou outil éteint, agent limité) : dès l'appel suivant, **conversations ouvertes comprises**. Voir [droits des serveurs et des outils MCP](mcp-permissions.md).

## Chacun son propre compte

Un serveur OAuth a par défaut **un seul** compte pour tout le monde : qui l'autorise prête sa messagerie, ses fichiers ou ses tickets à toutes les personnes dont l'agent peut se servir du serveur. En mode `enterprise`, faites utiliser à chacun le sien :

```yaml
mcp_servers:
  tickets:
    url: https://tickets.example.com/mcp
    auth: oauth
    accounts: personal      # shared (défaut) | personal
```

- Chacun se connecte et se déconnecte dans *Réglages › Intégrations › Mes connexions*. Le coffre de neo est requis : les jetons y sont gardés, chiffrés.
- Un appel utilise le compte de la personne propriétaire de la conversation, et là seulement. Il est refusé dans les salons, dans les fils où d'autres écrivent, dans une conversation où quelqu'un d'autre (un administrateur compris) a écrit tant que son propriétaire n'y a pas réécrit, et dans les travaux sans propriétaire. Une tâche planifiée utilise le compte de qui l'a créée. Il n'y a jamais de repli sur un compte partagé.
- La liste des outils du serveur est apprise à la connexion de la première personne. Vos droits par outil et par agent s'appliquent à tous.
- Les comptes d'un login désactivé ne sont plus utilisés ; effacer une personne révoque et supprime ses jetons. Le journal d'audit note quel compte a servi, pour quel serveur et quel outil. En mode `enterprise`, la carte d'approbation d'un connecteur dit de quel accès il se servira : le compte de la personne, ou l'accès partagé du serveur.
- Un hôte refusé à la connexion est autorisé par un administrateur (`mcp.oauth.allowed_hosts`).
- `client_credentials` et les programmes (stdio) restent partagés.

Un connecteur qui prend un **jeton** plutôt qu'une connexion (une forge, un service de déploiement) : mettez `${PERSONAL_TOKEN}` dans son en-tête, et chacun enregistre son propre jeton dans *Mes connexions*.

```yaml
mcp_servers:
  forge:
    url: https://forge.example.com/mcp
    headers:
      Authorization: "Bearer ${PERSONAL_TOKEN}"
    accounts: personal
```

Le jeton est gardé dans le coffre de neo, jamais réaffiché et masqué dans les journaux. Sans lui, l'appel est refusé ; il n'y a pas de repli sur un jeton partagé. neo l'essaie dès qu'il est enregistré, et dit ce que le connecteur a répondu s'il ne l'accepte pas ; il est gardé dans les deux cas. Le compte et les droits qu'il donne ne sont pas montrés.

## Les fichiers renvoyés par un connecteur

Une image, un son, un fichier ou une ressource que renvoie un outil est écrit dans l'espace de travail de la conversation, sous `connectors/<serveur>/`, et l'agent reçoit son chemin (un petit fichier texte lui est aussi donné tel quel). Un résultat de plus de 50 Kio est coupé pour l'agent, et il est gardé en entier dans un fichier. Le type vient du contenu, le nom est nettoyé, rien n'est ouvert ni exécuté, les secrets connus sont masqués dans les textes, et un fichier fait au plus 10 Mio (20 Mio par résultat). Sans espace de travail inscriptible, l'agent en est informé avec la raison. Les liens ne sont pas suivis : l'agent reçoit le nom, le type, la taille et l'adresse d'un fichier lié, et peut le demander au connecteur. Rien n'est encore affiché dans la conversation. Dans la conversation web, ces fichiers apparaissent sous l'outil qui les a reçus : une image est affichée, et chaque fichier se télécharge.

## 7. Vérifier

```bash
sudo ./install.sh check                              # service, compte, dossier
sudo scripts/verify-isolation.sh 16 17 18 19 20 21   # python3 requis
sudo scripts/diagnose-vps.sh                         # section « Démon MCP »
```

`mcp_cgroup_failed` dans `journalctl -u neo-mcp` : aucun serveur stdio ne pourra démarrer. Il faut un noyau 5.14 ou plus et la délégation de cgroup.

Puis, dans l'interface : testez le serveur (la liste de ses outils s'affiche), activez-le, ouvrez une nouvelle conversation et demandez une action. Une carte d'approbation doit apparaître.

## 8. Isolation entre serveurs

Chaque serveur stdio tourne dans une frontière à lui, posée par le noyau (Landlock) avant sa première instruction. Elle ne demande ni réglage, ni privilège de plus. Ce qu'elle retient dépend du noyau, et neo dit ce qu'il a obtenu :

| Niveau | Noyau | Ce qu'un autre serveur peut lui faire |
|---|---|---|
| `full` | Linux 6.12 ou plus (x86-64, ARM64) | rien de ce qui suit |
| `partial` | Linux 5.13 à 6.11, ou un autre processeur | l'arrêter ou lui envoyer un signal ; pas lire ses fichiers, ses secrets ni sa mémoire |
| `shared` | pas de Landlock | lire ses fichiers, ses secrets et sa mémoire, l'arrêter |

Le niveau s'affiche dans **Réglages › MCP › Droits effectifs**, dans le champ `isolation` de `GET /api/mcp/servers` et dans le journal du service (`journalctl -u neo-mcp`). `uname -r` donne votre noyau ; `cat /sys/kernel/security/lsm` doit contenir `landlock`.

En `full` ou en `partial`, un serveur :

- ne lit et n'écrit que **son propre dossier**, et lit ailleurs ce que le compte du service peut lire (le système, son programme), jamais le dossier d'un autre serveur ;
- ne peut lire ni l'environnement, ni la mémoire, ni les fichiers ouverts d'un autre serveur ;
- ne peut ni sortir de ses limites de mémoire, de processeur et de processus, ni changer celles d'un autre.

**Pour refuser un niveau plus faible**, mettez `mcp.require_isolation: true` : un serveur stdio ne démarre alors qu'en `full`. Par défaut, il démarre avec ce que le noyau donne.

### Les dossiers d'un serveur

```yaml
mcp_servers:
  notes:
    command: /usr/local/bin/notes-mcp
    files:
      read: [/srv/docs]       # les dossiers du système et celui-ci, rien d'autre
      write: [/srv/notes]     # lecture et écriture
```

- `read` absent : tout ce que le compte du service peut lire. `read: []` : les dossiers du système seulement (`/usr`, `/etc`, `/opt`…). Si le programme est ailleurs, ajoutez son dossier.
- `write` : le service lui-même doit aussi pouvoir y écrire : `sudo systemctl edit neo-mcp`, puis `ReadWritePaths=/srv/notes` sous `[Service]`, et donnez le dossier à `neo-mcp`. Deux serveurs qui reçoivent le même dossier le partagent.
- Un dossier qui n'existe pas, ou qui ne s'accorde jamais (celui d'un autre serveur, `/proc`, les cgroups), empêche le démarrage ; le journal de `neo-mcp` le nomme.
- Sans Landlock, un serveur qui a `files` n'est **pas lancé**.

### Après la mise à jour

`/tmp` était commun à tous les serveurs : ils peuvent encore le lire, plus y écrire. Les programmes qui suivent `TMPDIR` (presque tous) utilisent leur propre dossier. Pour celui qui tient à `/tmp`, mettez `files: { write: [/tmp] }`. Les fichiers qu'un serveur laisse dans son `tmp` ne sont pas effacés à sa place.

Là où `/proc` montre tous les processus (systemd avant 247, conteneur à vous), un programme lancé **par** un serveur ne peut pas lire son propre `/proc/self`.

Sous Linux 5.13 à 5.18, un programme ne peut pas déplacer un fichier d'un dossier à un autre en le renommant ; la plupart le copient alors.

### Ce que la frontière ne fait pas

- Les serveurs gardent le même compte (`neo-mcp`). La frontière est celle du noyau : une faille du noyau, ou root sur la machine, ouvre tout.
- Un serveur qui ouvre un socket Unix dans un dossier peut être joint par un autre qui en connaît le chemin.
- Un serveur peut changer les droits ou les dates d'un fichier du compte qu'il ne peut ni lire ni écrire.
- Le réseau est le même pour tous : ouvert sur Internet, ou coupé par [`network: false`](mcp-permissions.md#network-false).

## 9. Risques à connaître

- L'accès au serveur neo leur est fermé par le seul pare-feu du service.
- L'interdiction des lanceurs est une bonne habitude, pas une barrière : un interpréteur (`python3`, `node`) peut la contourner.
- Leur dossier, `/var/lib/neo-mcp`, n'a pas de taille maximale.
- Les secrets sont en clair dans la mémoire du service pendant qu'il tourne.

Analyse complète : [modèle de menace des skills, de MCP et de la mémoire](../contributing/security/threat-model-skills-mcp-memory.md).
