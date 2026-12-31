# Mettre à jour, sauvegarder, migrer

| Je veux… | Section |
|---|---|
| passer à une nouvelle version | [Mettre à jour](#mettre-à-jour) |
| garder une copie de mes données | [Sauvegarder et restaurer](#sauvegarder-et-restaurer) |
| annuler une mise à jour | [Revenir en arrière](#revenir-en-arrière) |
| reprendre une installation Hermes-rust, l'ancien nom de neo | [De Hermes-rust à neo](#de-hermes-rust-à-neo-10) |
| venir de hermes-agent (la version Python) | [Venir de hermes-agent](#venir-de-hermes-agent) |

## Mettre à jour

La commande dépend de votre mode d'installation : [serveur Linux](installation/vps-linux.md#mettre-à-jour), [docker compose](installation/docker-compose.md#mettre-à-jour), [Kubernetes + Tailscale](installation/kubernetes-tailscale.md#mettre-à-jour), [Kubernetes + SSO](installation/kubernetes-sso.md#mettre-à-jour), [Docker Sandboxes](installation/docker-sandboxes.md#mettre-à-jour), [poste local](installation/local.md#mettre-à-jour).

Sur un serveur Linux :

1. Lisez les [notes de version](https://github.com/NikkoAKstd/neo/releases).
2. [Sauvegardez](#sauvegarder-et-restaurer).
3. Ayez un accès de secours au serveur (console du fournisseur), au cas où Tailscale ne repartirait pas.
4. Lancez `neo update`. Les services s'arrêtent quelques instants.
5. Ouvrez l'interface, puis [vérifiez l'isolation](administration/verify-isolation.md).

`config.yaml`, `.env`, les conversations, les skills, la mémoire et les plugins sont conservés. La base est convertie au premier démarrage si la nouvelle version le demande.

La mise à jour peut aussi se faire depuis l'interface (*Réglages › Système › Mises à jour*), si le serveur a le droit de s'installer lui-même : voir [`update`](config/operations.md#update--mises-à-jour).

## Sauvegarder et restaurer

### Ce que contient une sauvegarde

`neo backup` crée une archive du dossier de données : configuration, conversations, profils, skills, mémoire. neo peut rester allumé pendant ce temps.

| Contenu | Dans l'archive ? |
|---|---|
| Clés (`.env`, coffre chiffré, jetons MCP) | seulement avec `--with-secrets` |
| Clé de déchiffrement du coffre | jamais : gardez-la à part |
| Espaces de travail de l'agent (`/var/lib/neo-tools`), données des serveurs MCP | jamais : à copier à part |

Une archive faite avec `--with-secrets` vaut toutes vos clés. Rangez-la en conséquence.

### Sauvegarder

```bash
neo backup -o /tmp/neo-$(date +%F).tar.gz --with-secrets
```

Sur un serveur Linux, la commande tourne sous le compte `neo` : écrivez dans un dossier ouvert comme `/tmp`, puis rangez l'archive hors du serveur (`sudo mv`, `scp`) et effacez-la de `/tmp`. Une archive existante n'est jamais écrasée. Une nouvelle est relue avant d'être annoncée.

Deux sauvegardes automatiques existent aussi : [configuration, profils et skills vers un dépôt Git privé](config/operations.md#backup--sauvegarde-vers-un-dépôt-git-privé), et [copies régulières de la base](enterprise.md#copies-de-la-base-et-conservation). Avec PostgreSQL, utilisez `pg_dump` : les conversations ne sont pas dans l'archive. Les copies de la base (`backups/`) ne vont pas dans l'archive : elle contient déjà la base.

### Restaurer

Sachez d'abord si l'archive est bonne, sans rien toucher : `neo restore sauvegarde.tar.gz --check`.

Sur votre poste, arrêtez `neo-server` s'il tourne, puis :

```bash
neo restore sauvegarde.tar.gz --force
```

Sans `--force`, neo refuse de restaurer par-dessus des données. Avec, il met d'abord l'ancien dossier de côté (`<dossier>.avant-restauration-<date>`). Une archive abîmée est refusée et ne change rien.

Sur un serveur Linux, il faut root, car le dossier est remplacé :

```bash
sudo systemctl stop neo
sudo env NEO_HOME=/var/lib/neo /usr/local/bin/neo-cli restore /chemin/sauvegarde.tar.gz --force
sudo chown -R neo: /var/lib/neo && sudo chmod 0700 /var/lib/neo
sudo systemctl start neo
```

Si l'archive ne contient pas les secrets, reprenez `.env` dans le dossier mis de côté : la commande pour le faire est affichée.

Perte du serveur, ordre des étapes, annuler une restauration : [Reprise après incident](recovery.md).

## Revenir en arrière

Pendant une mise à jour sur un serveur Linux, si les services ne repartent pas, l'installateur remet lui-même les programmes précédents et `config.yaml`.

Pour revenir plus tard à une version précise :

```bash
neo update --tag vX.Y.Z
```

**Une version plus ancienne refuse une base déjà convertie par une version plus récente.** Avant de convertir une base SQLite, neo la copie dans `backups/upgrades/`, dans le dossier de données, et garde les trois dernières copies. Pour revenir avec elle, sur un serveur Linux (les conversations créées depuis sont perdues) :

```bash
sudo systemctl stop neo
cd /var/lib/neo && sudo ls -t backups/upgrades
sudo mkdir -p mise-de-cote && sudo mv neo.db neo.db-wal neo.db-shm mise-de-cote/ 2>/dev/null
sudo install -o neo -g neo -m 600 backups/upgrades/NOM.db neo.db
neo update --tag vX.Y.Z
```

Si la copie ne peut pas être écrite (plus de place), la nouvelle version ne démarre pas et la base reste intacte : la version précédente marche toujours. Après une sauvegarde faite par vos soins, `NEO_SKIP_UPGRADE_COPY=1` dans l'environnement du serveur saute la copie.

**PostgreSQL n'est pas copié** : neo dit seulement dans son journal qu'il convertit la base. Faites un `pg_dump` ou un instantané avant de mettre à jour.

Si la commande `neo` ne répond plus, repassez par le script d'installation :

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash -s -- --tag vX.Y.Z --force
```

## De Hermes-rust à neo (1.0)

Hermes-rust s'appelle neo depuis la version 1.0 : la commande, les services, les comptes Linux, les dossiers, les
variables, le protocole et le mode Iris, devenu **Oracle**. Vos conversations, vos clés, votre mémoire et vos fichiers
sont repris. Rien n'est supprimé : ce qui est remplacé est d'abord mis de côté.

### Sur un VPS

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash
```

`hermes update`, l'ancienne commande, ne trouve plus les nouvelles versions. Pour voir d'abord le plan sans rien changer,
extrayez l'[archive de la version](https://github.com/NikkoAKstd/neo/releases/latest) et lancez-y
`sudo ./install.sh update --dry-run`.

La reprise arrête les services, renomme les comptes en gardant leurs numéros (aucun fichier ne change de propriétaire),
déplace les dossiers et le disque des outils, réécrit les unités et leurs réglages, puis démarre neo.

| Avant | Maintenant |
|---|---|
| `hermes`, `hermes-server`, `hermes-toolrunner` | `neo`, `neo-server`, `neo-toolrunner` (`hermes` reste, en lien) |
| services `hermes-rust`, `hermes-tools`, `hermes-mcp` | `neo`, `neo-tools`, `neo-mcp` |
| comptes `hermes`, `hermes-tools`, `hermes-mcp` | `neo`, `neo-tools`, `neo-mcp` (mêmes numéros) |
| `/var/lib/hermes-rust`, `/var/lib/hermes-tools`… | `/var/lib/neo`, `/var/lib/neo-tools`… (l'ancien chemin reste, en lien) |
| `/etc/hermes-rust` | `/etc/neo` |
| `hermes.db` | `neo.db` |

L'installation d'avant (unités, binaires, configuration, base) est gardée dans `/var/lib/neo-migration/before`. Pour y
revenir :

```bash
sudo ./install.sh revert-migration
```

**Les conversations écrites dans neo après la reprise ne sont pas dans la base d'avant** : revenez en arrière tôt, ou faites
d'abord un `neo backup`.

La reprise s'arrête avant tout changement dans deux cas :

- **un compte Linux `neo` existe déjà** et n'est pas celui du service (quelqu'un porte ce nom sur la machine) ;
- **les deux dossiers de données existent**, l'ancien et le nouveau, et contiennent chacun quelque chose.

Un autre programme s'appelle aussi `neo` (une pluie de code pour le terminal). S'il est installé, `command -v neo` dit
lequel répond ; le nôtre est `/usr/local/bin/neo`.

### Sur un Mac, ou sans service

`~/.hermes-rust` devient `~/.neo` au premier lancement de `neo` ou de `neo-server`, et l'ancien chemin reste en lien.
Arrêtez d'abord l'ancien serveur : une base encore ouverte arrête la reprise, sans rien déplacer. `~/.hermes` appartient à
hermes-agent et n'est jamais touché.

### Sur Kubernetes, dans Docker Sandboxes

Un volume ne change pas de nom tout seul : voir [Venir de Hermes-rust (Docker Sandboxes)](installation/docker-sandboxes.md#venir-de-hermes-rust).

### Ce qui marche encore sous l'ancien nom

- La commande `hermes`, qui lance `neo` et le rappelle.
- Les variables `HERMES_*` et `HERMES_RUST_*`, quand la variable `NEO_*` correspondante n'est pas posée. Votre `.env` et
  un `api_key_env: HERMES_LLM_KEY` n'ont pas à changer.
- Les sauvegardes faites avec `hermes backup`, que `neo restore` relit.

### Ce qui change pour vos propres outils

- **Applications iOS** : le protocole s'appelle `neo-gateway-v1`. hermes-conduit et hermex ne se connectent plus ; la WebUI
  marche sur téléphone.
- **Skills, plugins et scripts** écrits pour hermes-agent : remplacer `HERMES_SKILL_DIR` par `NEO_SKILL_DIR` et, dans
  `execute_code`, le module `hermes_tools` par `neo_tools`.
- **Supervision** : les métriques Prometheus commencent par `neo_`, le service OpenTelemetry s'appelle `neo`, et les
  en-têtes `X-Hermes-*` sont devenus `X-Neo-*`. Tableaux de bord, alertes et webhooks sont à reprendre.
- **Mode Iris** : la page est `/oracle/`, la commande `neo oracle`, les outils `oracle_*`. Les réglages, les notes et le
  travail en cours sont gardés ; la conversation, elle, repart de zéro. Si vous aviez modifié l'agent `iris`, il reste en
  service ; sinon l'agent `oracle` prend sa place et vous pouvez supprimer `iris`.
- **Dépôt GitHub** : `NikkoAKstd/neo`. GitHub redirige l'ancienne adresse ; pour un clone existant :
  `git remote set-url origin https://github.com/NikkoAKstd/neo.git`.

## Venir de hermes-agent

neo est une réécriture en Rust de [hermes-agent](https://github.com/nousresearch/hermes-agent). Pour reprendre ses skills et sa mémoire :

```bash
neo import-home ~/.hermes --dry-run     # montre ce qui serait repris
neo import-home ~/.hermes
```

Les skills sont analysés avant d'être copiés et n'écrasent rien. La mémoire n'est reprise que si celle de neo est vide. Ajoutez `--sessions` pour reprendre aussi les conversations. Les tâches planifiées et les secrets ne sont pas repris. Options : [`neo import-home`](cli/commands.md).
