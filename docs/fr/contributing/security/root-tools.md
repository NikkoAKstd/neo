# Outils sous root (phase de développement)

Statut : **opt-in, fermé par défaut, à retirer avant la production.**

## À quoi ça sert

Faire analyser le VPS lui-même par Neo (journaux, processus, services, Docker, disque, configuration système) : cela demande d'être root, ce que les démons d'outils ne sont jamais.

## Ce que c'est

Un démon d'outils de plus, `neo-tools-root.service`, qui tourne sous l'uid 0 **sans** le bac à sable des autres (`deploy/neo-tools-root.service`). Le serveur lui envoie les appels d'outils (shell, code, fichiers du workspace) des profils listés dans `tools.root_profiles`, et seulement eux ; les autres profils gardent leur démon isolé.

```yaml
# config.yaml (à la main ; l'agent et `config.set` ne peuvent pas écrire tools.*)
tools:
  enabled: true
  root_socket: /run/neo-tools-root/root.sock
  root_profiles: [default]
```

## Activer

```bash
sudo install -m 0755 target/release/neo-toolrunner /usr/local/bin/
sudo install -m 0644 deploy/neo-tools-root.socket deploy/neo-tools-root.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now neo-tools-root.socket
# ajouter root_socket / root_profiles dans config.yaml, puis :
sudo systemctl restart neo
```

Au démarrage, le serveur écrit sur stderr (journal) : `tools.root_profiles [...] : the tools of these profiles run as ROOT`.

## Retirer

Vider `tools.root_profiles` (ou retirer `root_socket`) puis `sudo systemctl restart neo` ; `sudo systemctl disable --now neo-tools-root.socket neo-tools-root.service`. Le profil retrouve son démon habituel.

## Ce qui est gardé

- Le démon **refuse** de tourner en root sans `--allow-root` (seule cette unité le passe), et `--allow-root` est refusé pour le démon MCP.
- Le socket n'est joignable que par l'utilisateur du serveur (`SocketUser=neo`, `0600`).
- `tools.root_socket` et `tools.root_profiles` sont dans `tools.*`, au **plancher** de l'outil `config` : un modèle ne peut ni les ouvrir ni les modifier. La validation refuse un socket relatif, un socket confondu avec celui du démon ordinaire ou rangé parmi les sockets de profils, un nom de profil invalide, un doublon, plus de 8 profils.
- Les **approbations** s'appliquent comme pour tout outil (autonomie, `approvals.*`, `tools.allow.always`) : chaque commande peut demander une carte.
- Le service reste sous `MemoryMax=400M`, `TasksMax=320`, `CPUQuota=150%` : une commande folle ne doit pas faire tomber le VPS ni le serveur.

## Ce qui n'est PAS gardé (à savoir)

- Une commande de ce démon lit `/var/lib/neo`, `/etc/neo.env` (clés des modèles), la base de sessions et les jetons, peut les modifier, tout installer, tout supprimer, ouvrir le réseau et la boucle locale. Les protections d'isolation de `threat-model-tools.md` **ne s'appliquent pas** à ce démon ; `scripts/verify-isolation.sh` ne le vérifie pas.
- Les approbations deviennent la **seule** barrière. En autonomie « tout », un modèle (ou une injection de prompt dans une page web, un fichier ou un message lus pendant l'analyse) obtient un shell root. Gardez l'autonomie à « demander » pour ce profil, et relisez chaque commande.
- Les contenus lus pendant une analyse (journaux, fichiers) sont non fiables : ne pas laisser l'agent exécuter ce qu'ils lui disent de faire.
- Les workspaces du profil root sont dans `/var/lib/neo-tools-root` (0700, root), à part de `/var/lib/neo-tools`.

## Avant la production

Retirer l'activation (voir « Retirer »), supprimer les unités et `/var/lib/neo-tools-root`, laisser `root_profiles: []`.
