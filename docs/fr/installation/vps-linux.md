# Installer neo sur un serveur Linux (VPS)

**Pour qui** : vous avez un serveur Linux et vous voulez votre agent disponible en permanence, depuis un navigateur, un téléphone ou un terminal. C'est le mode le plus complet.

neo s'installe comme un service. L'accès passe par **Tailscale**, un réseau privé entre vos appareils : rien n'est exposé sur Internet.

## Ce qu'il vous faut

- **Un serveur** Debian ou Ubuntu récent, `x86_64` ou `arm64`, avec systemd, cgroup v2 et un noyau 5.14 ou plus. Les deux sont [essayés à chaque version](../contributing/real-conditions.md) sur Ubuntu 24.04 (arm64) et 26.04 (x86_64).
- **Un accès root** (ou `sudo`).
- **Tailscale** installé et connecté sur le serveur et sur vos appareils, avec le HTTPS activé dans votre tailnet (votre réseau Tailscale).
- **Une clé d'API** pour le modèle. L'installateur la demande sans l'afficher.
- **Environ 2 Go de disque** pour l'espace de travail des outils (réglable).
- `python3` sur le serveur, pour que l'agent puisse exécuter du code.

L'installateur vérifie ces points et s'arrête avant tout changement s'il manque l'essentiel.

## Installer

1. Sur le serveur, lancez cette commande en remplaçant `EMAIL` par votre login Tailscale :

   ```bash
   curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash -s -- --tailscale-login EMAIL
   ```

   Le script télécharge la dernière version, vérifie sa somme de contrôle, puis lance `install.sh`. Pour vérifier aussi qui l'a construite : [Vérifier une version](../contributing/supply-chain.md).

2. Répondez aux questions : confirmation, clé du modèle, clé Tavily (facultative, pour la recherche web).

3. À la fin, le script affiche un résumé. Zéro échec : c'est installé.

**Voir le plan sans rien changer** :

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
cd ~/neo && sudo ./install.sh --dry-run --yes
```

**Dépôt privé** : l'adresse ci-dessus n'est alors pas publique. Copiez `deploy/get.sh` sur le serveur et connectez-vous avec `gh auth login`, ou fournissez `GH_TOKEN`.

### Ce que fait l'installateur

- Il crée des comptes système séparés : `neo` (le serveur), `neo-tools` (les outils de l'agent), `neo-mcp` (les serveurs MCP), et un compte pour les harnais externes.
- Il pose les programmes dans `/usr/local/bin` et l'interface web dans `/usr/local/share/neo/web`.
- Il crée un disque de taille fixe pour les outils (2 Go par défaut), afin que l'agent ne puisse pas remplir le serveur.
- Il installe et démarre les services, active les outils et ajoute votre login aux personnes autorisées.
- Il déclare dans `config.yaml` les commandes `gh` et `git` à identifiants, qui demandent un jeton GitHub que vous seul ajoutez (`--no-cli-credentials` pour ne pas les déclarer).
- Il publie le serveur dans votre tailnet avec `tailscale serve`. Il refuse de continuer si **Tailscale Funnel**, qui ouvrirait l'accès à tout Internet, est actif.

Il peut être relancé sans risque : ce qui est déjà en place n'est pas refait. `config.yaml` est sauvegardé (`config.yaml.bak-<date>`) avant chaque modification.

## Vérifier que ça marche

1. `tailscale serve status` affiche l'adresse. Ouvrez `https://<serveur>.<tailnet>.ts.net/` depuis un de vos appareils et envoyez un message.
2. Dans l'interface, demandez : « liste les fichiers de ton espace de travail, puis crée notes.md ». Une carte d'approbation doit apparaître avant l'écriture.
3. Récupérez les scripts de contrôle, puis vérifiez l'installation et l'isolation des outils :

   ```bash
   curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
   cd ~/neo
   sudo ./install.sh check
   sudo scripts/verify-isolation.sh     # arrête neo le temps des contrôles, puis le relance
   ```

   Le second script éprouve l'isolation sur votre machine. Il doit finir par « Les 33 critère(s) demandés sont vérifiés. ». Une ligne `SAUT` signifie « non vérifié ». Détail : [Vérifier l'isolation](../administration/verify-isolation.md).

## Mettre à jour

Depuis un compte qui a `sudo` :

```bash
neo update --check      # y a-t-il une version plus récente ?
neo update              # télécharge, vérifie, installe
```

Lancez-la dans un terminal : le service lui-même n'a pas les droits root ; par défaut, l'interface web se contente d'annoncer les nouvelles versions et de renvoyer à cette commande.

### Depuis les réglages

Pour avoir un bouton **Installer** dans Réglages › Système, lancez une fois :

```bash
neo update --force -- --ui-update
```

Cela active un petit service root qui ne fait qu'une chose : `neo update`. Le serveur peut seulement le déclencher. Il ne choisit ni la version, ni le dépôt, ni une option, et rien de ce qu'il envoie n'est lu. Ce que cela coûte : un serveur neo compromis pourrait lancer sans vous l'installation de la dernière version officielle. Les mises à jour suivantes gardent ce choix ; `--no-ui-update` l'annule. Si une mise à jour échoue, la page dit pourquoi, et le journal complet est dans `journalctl -u 'neo-update@*'`.

### Après une mise à jour

La configuration, les clés, les conversations, les skills et la mémoire sont conservés. Si les services ne repartent pas, l'installateur remet lui-même les programmes précédents. Relancez ensuite `verify-isolation.sh`.

Pensez à faire une sauvegarde avant : voir [Migration, sauvegarde et restauration](../migration.md).

## Revenir en arrière

Installez une version précise :

```bash
neo update --tag vX.Y.Z
```

**Limite** : une version plus ancienne refuse une base de données déjà convertie par une version plus récente. Dans ce cas, il faut aussi [restaurer une sauvegarde](../migration.md#sauvegarder-et-restaurer) faite avant la mise à jour ; les conversations créées depuis sont perdues.

## Désinstaller

Depuis le dossier de l'archive (`~/neo`, voir plus haut) :

```bash
sudo ./install.sh uninstall            # retire services et programmes, garde vos données
sudo ./install.sh uninstall --purge    # supprime AUSSI données, clés, conversations et comptes
sudo tailscale serve reset             # retire la publication dans le tailnet
```

`--purge` est définitif : il faut écrire `PURGER` pour confirmer. `tailscale serve reset` retire toutes les publications `serve` de la machine, pas seulement celle de neo.

## Installer sans la release GitHub

### Compiler sur votre poste

Il faut Rust (version de `rust-toolchain.toml`) avec la cible `x86_64-unknown-linux-gnu` (ou `aarch64-unknown-linux-gnu`, avec `--target`), `zig`, `cargo-zigbuild`, et Node 20 ou plus pour l'interface web. Le script dit ce qui manque.

```bash
# sur votre poste, dans le dépôt
scripts/package-release.sh
scp dist/neo-*-linux.tar.gz utilisateur@serveur:

# sur le serveur
mkdir -p neo && tar xzf neo-*-linux.tar.gz -C neo && cd neo
sha256sum -c SHA256SUMS
sudo ./install.sh --tailscale-login EMAIL      # la première fois
sudo ./install.sh update                       # les fois suivantes
```

Sans `npm`, l'archive ne contient pas l'interface web, et le script le signale.

### Compiler sur le serveur

Pour un serveur déjà installé, sans machine de compilation sous la main. Lancez la commande depuis une copie du dépôt, de préférence dans `tmux` : la compilation est longue.

```bash
sudo deploy/build-on-vps.sh --dry-run                    # le plan
sudo deploy/build-on-vps.sh --ref vX.Y.Z --then-update   # compile, puis met à jour
```

La compilation tourne dans un service limité en mémoire, sans accès aux données ni aux clés de neo. Le service `neo` est arrêté pendant ce temps (`--no-stop` pour l'éviter). L'interface web n'est pas construite ici : construisez `web/out` sur votre poste, copiez-le, puis passez `--web-dir <dossier>` à `install.sh update`.

## Options de l'installateur

À placer après `sudo ./install.sh`, ou après `--` avec `get.sh` et `neo update`.

| Option | Effet |
|---|---|
| `--dry-run` | affiche le plan, ne change rien |
| `--yes`, `-y` | ne pose pas les questions ordinaires |
| `--tailscale-login NOM` | ajoute une personne autorisée |
| `--web-dir`, `--bin-dir` | prend l'interface ou les programmes dans ces dossiers |
| `--tools-disk-size 2G`, `--tools-disk-path CHEMIN` | taille et emplacement du disque des outils |
| `--allow-resolvers` | ouvre aux outils les résolveurs DNS privés de la machine ([pourquoi](../administration/isolated-tools.md#3-dns-des-outils)) |
| `--tools-root NOM:MODE:CHEMIN`, `--clear-tools-roots` | donne à l'agent un [dossier du serveur](../administration/host-folders.md) |
| `--tools-network open\|allowlist\|deny`, `--tools-network-allow HÔTE`, `--clear-tools-network` | limite le [réseau des commandes](../administration/network-and-packages.md) |
| `--tools-namespaces allow\|deny` | `allow` (défaut) laisse neo isoler son git du réseau, ce que demandent le mode Code et le panneau Git ; `deny` le refuse, et reste en place aux mises à jour ([ce que cela coûte](../troubleshooting.md#le-mode-code-ne-peut-pas-isoler-ses-commandes)) |
| `--mcp-allow-launchers` | autorise `npx`, `uvx`… pour les [serveurs MCP](../administration/mcp-servers.md) |
| `--share-folder UTILISATEUR`, `--no-share-folder` | `~/neo-share` : les dossiers que vous [prêtez aux agents](../administration/host-folders.md#dossier-de-partage--prêter-un-dossier-sans-sudo) sans `sudo` |
| `--single-tools-daemon` | un seul démon d'outils pour tous les agents, au lieu d'[un compte par agent](../administration/isolated-tools.md#6-un-compte-par-agent) |
| `--agent-homes UTILISATEUR`, `--no-agent-homes` | [un dossier sous `/home` pour chaque agent](../administration/isolated-tools.md#les-dossiers-des-agents-sous-home), lisible par `UTILISATEUR` |
| `--engine` | un compte dédié pour les [harnais externes](../config/tools.md#harnais-sous-un-uid-dédié-engines) |
| `--ui-update`, `--no-ui-update` | active ou retire le [bouton Installer](#depuis-les-réglages) de l'interface web |
| `--cli-repo PROPRIÉTAIRE/DÉPÔT`, `--no-cli-credentials` | règle ou refuse l'accès de l'agent aux [commandes à identifiants](../administration/credential-commands.md) |

Sans terminal, les clés se passent par les variables `NEO_LLM_KEY` et `NEO_TAVILY_KEY`, jamais en argument.

## Où sont les choses

| Quoi | Où |
|---|---|
| Configuration, clés, conversations, skills, mémoire | `/var/lib/neo` (`config.yaml`, `.env`, `neo.db`, `skills/`, `memories/`) |
| Espaces de travail de l'agent | `/var/lib/neo-tools` (aussi sous `/home` avec `--agent-homes`) |
| Données des serveurs MCP | `/var/lib/neo-mcp` |
| Journaux | `journalctl -u neo`, `-u neo-tools`, `-u neo-mcp` |

## En cas de problème

- **« Accès refusé » dans le navigateur** : votre login Tailscale n'est pas dans `auth.allowed_logins`. Relancez `sudo ./install.sh --tailscale-login EMAIL`.
- **Le serveur ne démarre pas** : `journalctl -u neo -n 50`, puis [Dépannage](../troubleshooting.md).
- **« … est un lien symbolique : refusé »** : l'installateur ne touche jamais un dossier de données remplacé par un lien. C'est le cas d'une très ancienne installation dont l'état est resté dans `/var/lib/private/neo`. Vérifiez où pointe le lien, puis, service arrêté et sauvegarde faite :

  ```bash
  sudo systemctl stop neo
  sudo cp -a /var/lib/private/neo /root/neo-sauvegarde
  sudo rm /var/lib/neo                         # le lien seulement
  sudo mv /var/lib/private/neo /var/lib/neo
  sudo chown -R neo: /var/lib/neo && sudo chmod 0700 /var/lib/neo
  ```

- **Le montage du disque des outils échoue** : voir [Le disque des outils](../administration/isolated-tools.md#2-le-disque-des-outils).

## Et ensuite

- [Administrer les outils de l'agent](../administration/README.md) : dossiers du serveur, réseau, serveurs MCP.
- [Configurer les modèles et les budgets](../config.md).
- [L'interface web](../web.md) et [la ligne de commande](../cli.md).
- Pour une équipe : [mode entreprise](../enterprise.md) et [haute disponibilité](../high-availability.md).
