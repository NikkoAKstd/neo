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

Ce que voit un serveur stdio : `PATH`, `LANG`, `HOME` (`/var/lib/neo-mcp/servers/<nom>`) et ses propres `env`. Il ne voit ni les données de neo, ni les espaces de travail, ni votre réseau privé.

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

## 7. Vérifier

```bash
sudo ./install.sh check                              # service, compte, dossier
sudo scripts/verify-isolation.sh 16 17 18 19 20 21   # python3 requis
sudo scripts/diagnose-vps.sh                         # section « Démon MCP »
```

`mcp_cgroup_failed` dans `journalctl -u neo-mcp` : aucun serveur stdio ne pourra démarrer. Il faut un noyau 5.14 ou plus et la délégation de cgroup.

Puis, dans l'interface : testez le serveur (la liste de ses outils s'affiche), activez-le, ouvrez une nouvelle conversation et demandez une action. Une carte d'approbation doit apparaître.

## 8. Risques à connaître

- **Les serveurs stdio partagent le même compte** et peuvent lire les secrets les uns des autres. Ne mettez pas côte à côte un serveur douteux et un serveur qui détient un jeton précieux.
- L'accès au serveur neo leur est fermé par le seul pare-feu du service.
- L'interdiction des lanceurs est une bonne habitude, pas une barrière : un interpréteur (`python3`, `node`) peut la contourner.
- Leur dossier, `/var/lib/neo-mcp`, n'a pas de taille maximale.
- Les secrets sont en clair dans la mémoire du service pendant qu'il tourne.

Analyse complète : [modèle de menace des skills, de MCP et de la mémoire](../contributing/security/threat-model-skills-mcp-memory.md).
