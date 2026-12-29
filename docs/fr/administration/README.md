# Administrer neo sur un serveur Linux

Ces pages s'adressent à la personne qui a l'accès root du serveur. Elles supposent neo [installé](../installation/vps-linux.md).

| Je veux… | Page |
|---|---|
| comprendre et régler les outils de l'agent : limites, disque, DNS, recherche web, tâches planifiées | [Outils isolés](isolated-tools.md) |
| donner à l'agent un dossier du serveur | [Dossiers de l'hôte](host-folders.md) |
| limiter le réseau des commandes, permettre `pip install` | [Réseau et paquets](network-and-packages.md) |
| brancher des serveurs MCP locaux | [Serveurs MCP](mcp-servers.md) |
| laisser l'agent se servir de `gh` et de `git` avec un jeton qu'il ne voit pas | [Commandes à identifiants](credential-commands.md) |
| raccourcir ce que le modèle lit de la sortie d'une commande | [Sorties raccourcies](compact-output.md) |
| vérifier que l'isolation tient sur ma machine | [Vérifier l'isolation](verify-isolation.md) |
| mettre à jour, sauvegarder, restaurer | [Migration et sauvegardes](../migration.md) |
| ouvrir neo à une équipe | [Mode entreprise](../enterprise.md), [haute disponibilité](../high-availability.md) |

## Les services

| Service | Compte | Rôle | Mémoire au plus |
|---|---|---|---|
| `neo` | `neo` | le serveur : conversations, modèles, interface web | 350 Mo |
| `neo-tools` | `neo-tools` | les outils de l'agent : fichiers, commandes, code, lecture web | 400 Mo |
| `neo-mcp` | `neo-mcp` | les serveurs MCP locaux | 288 Mo |
| `neo-engine` | `neo-engine` | les [harnais externes](../config/tools.md#harnais-sous-un-uid-dédié-engines), inactif sans `--engine` | 768 Mo |

`neo-tools`, `neo-mcp` et `neo-engine` ne démarrent qu'au premier besoin.

## Trois règles

- **Le compte root et vous décidez, pas l'agent.** Les dossiers ouverts, le réseau et les serveurs MCP se règlent dans des fichiers que l'agent ne peut pas modifier.
- **En cas de désaccord, le plus strict gagne** entre `config.yaml` et les fichiers de `/etc/neo`.
- **Relancez [la vérification](verify-isolation.md)** après chaque mise à jour et après chaque changement décrit ici.

> **Outils sous root.** Un mode réservé au développement laisse l'agent travailler sous root. Il est fermé par défaut et ne doit pas rester sur un serveur en service : [ce qu'il ouvre et comment le retirer](../contributing/security/root-tools.md).
