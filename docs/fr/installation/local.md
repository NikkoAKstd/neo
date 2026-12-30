# Installer neo sur votre poste (Mac, Linux)

**Pour qui** : vous voulez neo dans votre **terminal** ou votre **éditeur**, sans serveur. C'est aussi la façon la plus rapide de l'essayer.

Vos conversations, vos réglages et vos clés sont dans un dossier de votre poste, `~/.neo`.

**Ce que ce mode ne donne pas** :

- **Pas d'outils isolés sur un Mac** ; sur Linux, ils sont [en option](#outils-isolés-sur-linux). Sans eux, l'agent a des fichiers et des commandes dans un éditeur, et dans le terminal si vous le demandez avec [`neo --tools local`](../cli.md#outils-sur-votre-machine---tools-local) ; ils tournent **sous votre compte** : lisez [ce qui vous protège](../editors.md#où-lagent-travaille).
- **Pas de tâches planifiées** tant que `neo-server` ne tourne pas.

Le détail pour un Mac : [ce qui marche et ce qui ne marche pas](#sur-un-mac--ce-qui-marche-ce-qui-ne-marche-pas).

Pour des outils isolés sur un Mac ou Windows : [Docker Sandboxes](docker-sandboxes.md). Pour tout avoir en permanence : [serveur Linux](vps-linux.md).

## Ce qu'il vous faut

- Un Mac (Apple Silicon ou Intel), ou un Linux `x86_64` ou `arm64`.
- Une clé d'API pour un modèle, ou un modèle local comme Ollama.

Il n'y a pas de version Windows : utilisez [Docker Sandboxes](docker-sandboxes.md).

## Installer

### Sur un Mac, avec Homebrew

```bash
brew install nikkoakstd/tap/neo
```

Homebrew installe `neo`, `neo-server` et l'interface web, pour Apple Silicon et Intel, et `brew upgrade` les tient à jour. Donnez le nom complet : la formule `neo` tout court est un autre programme, et le nom complet suffit à Homebrew 6 pour accepter cette formule d'un dépôt tiers.

Seules les versions stables y sont. Pour une préversion ou une version précise, utilisez le script.

### Sur un Mac, avec le script

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash
```

Le script vérifie l'archive, puis pose `neo` et `neo-server` dans `~/.local/bin` et l'interface web dans `~/.local/share/neo/web`. Pour un autre dossier : `| bash -s -- --prefix DOSSIER`. Si `~/.local/bin` n'est pas dans votre `PATH`, il affiche la ligne à ajouter.

### Sur Linux

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --cli
```

Comme sur un Mac, `neo` et `neo-server` vont dans `~/.local/bin` et l'interface web dans `~/.local/share/neo/web`, sans `sudo`. Sans `--cli`, le script installe le service complet du [mode serveur](vps-linux.md).

#### Outils isolés sur Linux

Le script propose ensuite d'installer les outils isolés : l'agent a alors des fichiers, des commandes, `execute_code` et le mode Code dans le terminal aussi. `--tools` les installe sans demander, `--no-tools` ne les propose pas ; pour les ajouter plus tard, relancez la commande avec `--cli --tools`.

- **Ce qu'il faut** : `sudo`, systemd, cgroup v2, un noyau 5.14 ou plus récent (Debian 12, Ubuntu 22.04 et suivants) et 2 Gio de disque.
- **Ce qui est installé** : un service système, `neo-tools`, le même que sur un serveur. Il lance les commandes de l'agent sous un compte à part et démarre au premier usage. Seul votre compte peut lui parler : une seule personne par machine peut donc s'en servir.
- **Ce que l'agent voit** : un espace de travail à lui, pas vos fichiers : votre dossier personnel lui est caché. Pour lui donner un dossier, ajoutez `-- --tools-root NOM:rw:/chemin` à la commande d'installation, puis suivez [les dossiers de l'hôte](../administration/host-folders.md#3-droits) à partir de l'étape 3.
- **Dans un éditeur**, neo s'en sert aussi, et ne travaille donc plus dans le dossier ouvert. Pour qu'il y reste : [`neo acp --tools editor`](../editors.md#où-lagent-travaille).

### Depuis les sources

Pour une autre architecture, ou pour modifier le code. Il faut Rust (version de `rust-toolchain.toml`) et un compilateur C.

```bash
cargo build --release -p neo-cli
install -m 0755 target/release/neo ~/.local/bin/neo
```

### Régler le modèle

```bash
neo setup
```

Cet assistant demande le fournisseur, la clé et le modèle par défaut. La clé va dans `~/.neo/.env`.

## Vérifier que ça marche

```bash
neo doctor                  # dossier, configuration, base, clé du modèle
neo -q "bonjour" -Q         # une question, la réponse seule
neo                         # la conversation interactive ; /help liste les commandes
neo --tools local           # la même, en travaillant dans le dossier courant, sans isolation
```

## Dans votre éditeur

VS Code, Zed, JetBrains et tout éditeur compatible ACP : [neo dans un éditeur](../editors.md). Pour Zed, par exemple : `neo acp install zed`.

## Piloter un neo installé ailleurs

Si neo tourne déjà sur votre serveur, la CLI peut lui parler depuis votre poste, sans clé ni base locale :

```bash
neo --server https://neo.<tailnet>.ts.net
```

La conversation et les outils restent sur le serveur. Il faut Tailscale sur les deux machines. Détail : [serveur distant](../cli/remote.md).

## L'interface web sur votre poste

`neo-server` sert la page, mais il ne laisse entrer personne sans identité vérifiée : ouvrir `http://127.0.0.1:9119` directement ne marche pas. Il faut Tailscale sur le poste.

1. Ajoutez votre login Tailscale à `~/.neo/config.yaml` :

   ```yaml
   auth:
     allowed_logins: ["vous@example.com"]
   ```

2. Lancez le serveur :

   ```bash
   neo-server                                        # installé avec Homebrew
   NEO_WEB_DIR=~/.local/share/neo/web neo-server     # installé avec le script
   ```

3. Publiez-le dans votre tailnet, jamais avec `funnel` :

   ```bash
   tailscale serve --bg 9119
   tailscale serve status        # l'adresse à ouvrir
   ```

## Sur un Mac : ce qui marche, ce qui ne marche pas

Les outils isolés de neo demandent un noyau Linux. Sur un Mac, ce que l'agent peut faire dépend donc de l'endroit d'où vous lui parlez :

| | Terminal (`neo`) et interface web | Éditeur (`neo acp`, VS Code), ou terminal avec `neo --tools local` |
|---|---|---|
| Conversation, mémoire, skills, serveurs MCP distants (HTTP) | oui | oui |
| Lire et modifier des fichiers, lancer des commandes | non | oui, dans le dossier, **sous votre compte, sans isolation** |
| Recherche web | oui, une fois un [fournisseur](../config/web-and-screen.md#web--outils-web) réglé | oui, une fois un fournisseur réglé |
| Lire une page web (`web_fetch`) | oui, une carte par site | oui, une carte par site |
| Artefacts, liste de tâches de l'agent | non | oui |
| Sous-agents, mode Matrix | non | oui, dans le dossier |
| `execute_code` | non | oui, avec un `python3` (outils de développement d'Apple ou Homebrew), sans isolation |
| Navigateur, mode Code | non | non |
| Serveurs MCP locaux (`command`) | non | non |

Pour chercher sur le web sans clé, mettez `web.search.provider: duckduckgo` dans `~/.neo/config.yaml` ; les autres fournisseurs en demandent une.

Ne mettez pas `tools.enabled: true` sur un Mac : le démon d'outils n'y existe pas, et l'agent perdrait les outils de ce tableau en l'attendant.

Le serveur a aussi ses limites :

- **Rien ne le lance à votre place.** Aucun service `launchd` n'est fourni : `neo-server` tourne tant que son terminal est ouvert et que le Mac est éveillé. Les tâches planifiées, qui ne tournent que là, s'arrêtent avec lui et n'ont pas plus d'outils que l'interface web.
- **L'interface web demande Tailscale**, même pour vous seul ([plus haut](#linterface-web-sur-votre-poste)).
- **Une mise à jour lancée depuis l'interface web arrête le serveur** : relancez-le. Avec Homebrew, l'interface vous renvoie à `brew upgrade neo`.

Dans l'autre sens, un neo installé sur un serveur peut se servir de l'écran de votre Mac, à titre expérimental : [prêter son ordinateur](../computer-use.md#votre-propre-ordinateur).

**Pourquoi neo ne confine pas ces commandes sur un Mac.** Sur Linux, une commande peut être enfermée avec ce que le noyau offre à tout programme. macOS n'a pas d'équivalent sur lequel neo puisse compter :

- `sandbox-exec` existe toujours, mais Apple le déclare obsolète dans son propre manuel et ne documente pas ses règles : une mise à jour de macOS pourrait les relâcher sans que rien ne le montre. Homebrew et l'outil de compilation de Swift s'en servent déjà, et un bac à sable ne peut pas être lancé dans un autre : dessous, `brew install` ou `swift build` peuvent échouer.
- L'App Sandbox est fait pour des applications signées qui déclarent leurs besoins à l'avance, pas pour des commandes quelconques.
- Surveiller les accès d'un programme (Endpoint Security) demande une autorisation qu'Apple accorde au cas par cas.

Reste une machine virtuelle, et c'est ce que donne Docker Sandboxes. neo préfère dire que rien n'est isolé plutôt que promettre une protection qu'il ne peut pas garantir.

**Pour lever ces limites sans quitter votre Mac** : [Docker Sandboxes](docker-sandboxes.md), où neo tourne dans une petite machine virtuelle Linux, avec ses outils isolés et une page web sans Tailscale. Ou gardez neo sur un [serveur Linux](vps-linux.md) et parlez-lui avec [`neo --server`](#piloter-un-neo-installé-ailleurs).

## Mettre à jour

- **Mac, avec Homebrew** : `brew update && brew upgrade neo`. `neo update` ne fait rien ici, et le dit.
- **Mac, avec le script** : `neo update --check`, puis `neo update`.
- **Linux** : `neo update --check`, puis `neo update`. Il met aussi à jour les outils isolés si vous les avez, avec `sudo`. Depuis une version sans `--cli`, refaites une fois l'[installation](#sur-linux) : son `neo update` installerait le service complet.
- **Depuis les sources** : `git pull`, puis recompilez.

Sauvegardez avant avec `neo backup`.

## Revenir en arrière

- **Mac, avec Homebrew** : la formule ne garde que la dernière version. Désinstallez-la (`brew uninstall neo`), puis installez l'ancienne avec le script, en ajoutant `-s -- --tag vX.Y.Z` après `bash`.
- **Mac ou Linux, avec le script** : `neo update --tag vX.Y.Z`.

Une version plus ancienne refuse une base déjà convertie par une version plus récente. neo garde une copie d'avant chaque conversion dans `~/.neo/backups/upgrades/` : arrêtez neo, mettez de côté `neo.db`, `neo.db-wal` et `neo.db-shm`, et mettez la copie à la place de `neo.db`. Ou restaurez votre sauvegarde : `neo restore <archive> --force`.

## Désinstaller

Avec Homebrew : `brew uninstall neo`. Sinon, il n'y a pas de script, supprimez les fichiers :

```bash
rm ~/.local/bin/neo ~/.local/bin/neo-server
rm -r ~/.local/share/neo                          # l'interface web
```

Les outils isolés d'un Linux se retirent d'abord, avec l'espace de travail de l'agent (`--purge` ; sans cette option, il reste) :

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
cd ~/neo && sudo ./install.sh uninstall --purge
neo config set tools.enabled false                # seulement si vous gardez neo
```

Vos données restent dans `~/.neo` ; supprimez ce dossier pour tout effacer, conversations et clés comprises.

## Et ensuite

- [La ligne de commande](../cli.md)
- [Neo dans un éditeur](../editors.md)
- [Configurer les modèles et les budgets](../config.md)
- [Dépannage](../troubleshooting.md)
