# Reprise après incident

Comment être sûr qu'une sauvegarde est bonne, comment revenir après une perte, et comment annuler une restauration. Les commandes sont celles d'un serveur Linux ; ailleurs, seuls le dossier et la façon d'arrêter neo changent. L'usage courant de `neo backup` : [Sauvegarder et restaurer](migration.md#sauvegarder-et-restaurer).

## À quoi s'attendre

Ce sont les objectifs que vise neo, pas une garantie : ils dépendent de la fréquence et de l'endroit de vos copies.

| | Avec quoi | Vous perdez au plus | De retour en |
|---|---|---|---|
| Mise à jour qui tourne mal | la copie faite avant chaque conversion de la base | ce qui a été écrit depuis la mise à jour | 5 minutes |
| Base cassée, fausse manœuvre | `db_backup`, toutes les 24 h par défaut | l'intervalle réglé (1 h au plus court) | 15 minutes |
| Serveur perdu | la dernière archive rangée **ailleurs** | le temps écoulé depuis cette archive | 1 heure, avec l'archive, `.env` et la clé du coffre sous la main |

Une copie sur le même disque ne survit pas à la perte de ce disque. Envoyez les archives ailleurs, et chronométrez une restauration une fois : c'est le seul chiffre qui vaille pour votre serveur.

## Quoi garder, et où

| À garder | Fait par | Sans cela |
|---|---|---|
| L'archive | `neo backup --with-secrets`, chaque jour | tout est perdu |
| **La clé du coffre** (le fichier de `vault.key_file`, ou `NEO_VAULT_KEY`) | une copie par vos soins, **loin des archives** | le coffre est illisible : ses clés sont à ressaisir |
| `.env`, `vault.enc`, `mcp-tokens`, `hooks.key` | dans l'archive avec `--with-secrets`, sinon une copie par vos soins | clés à ressaisir, serveurs MCP à reconnecter, secrets des webhooks à renouveler |
| Avec PostgreSQL, la base | `pg_dump` ou les copies de l'hébergeur | les conversations sont perdues : **elles ne sont pas dans l'archive** |
| Espaces de travail de l'agent (`/var/lib/neo-tools`), données des serveurs MCP | une copie par vos soins | les fichiers sur lesquels les agents travaillaient |
| Unités systemd, reverse proxy, Tailscale | l'installeur, vos propres notes | à refaire |

`neo backup` nomme aussi, à la fin, ce qu'il a laissé de côté : liens, fichiers spéciaux, noms trop longs.

## Les copies faites par neo, hors du serveur

neo peut faire lui-même l'archive, la chiffrer, l'envoyer ailleurs, et dire quand cela ne marche plus.

```yaml
backup:
  full:
    enabled: true
    to: s3://mon-bucket/neo          # ou azure://compte/conteneur/neo, gs://bucket/neo, /mnt/sauvegardes
    key_env: NEO_BACKUP_KEY          # openssl rand -base64 32, dans .env ou l'environnement
    key_kept_apart: true             # vous gardez cette clé et celle du coffre loin des copies
    interval_h: 24
```

| Stockage | Accès |
|---|---|
| `s3://` (AWS, ou MinIO et autres avec `endpoint`) | `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, au besoin `AWS_SESSION_TOKEN`, dans `.env` ou l'environnement ; `region` |
| `azure://compte/conteneur` | l'identité du serveur ([identité de charge de travail](installation/kubernetes-identity.md)), ou `AZURE_STORAGE_SAS_TOKEN` |
| `gs://` | l'identité de la machine Google Cloud |
| un dossier | un disque ou un partage monté d'ailleurs, où neo peut écrire |

Donnez au compte les droits les plus petits : écrire, lire et lister. Avec `delete: false`, neo ne supprime jamais et n'a pas besoin de ce droit : laissez le stockage appliquer sa conservation. Sinon neo garde la dernière copie de chacun des `keep_days` derniers jours (7), des `keep_weeks` semaines (4) et des `keep_months` mois (6), et supprime les autres **après** l'arrivée d'une nouvelle ; la dernière copie bonne n'est jamais supprimée.

- **Chiffrement** : AES-256-GCM avant tout départ ; le stockage n'a jamais la clé. **Sans `key_env`, les copies ne sont pas chiffrées et ne contiennent pas les secrets** (`.env`, `vault.enc`, `mcp-tokens`, `hooks.key`) : il faudrait les ressaisir.
- **Vérification** : la première copie, puis une sur `verify_every` (7), est reprise du stockage et restaurée dans un dossier temporaire, comme `neo restore --check`.
- **Alertes** : la carte Réglages › Système › Sauvegarde montre la dernière copie bonne, son âge, sa taille et ce qu'elle ne contient pas ; un échec et une copie trop ancienne (trois périodes) apparaissent dans le Docteur, dans les notifications des administrateurs et dans les métriques (`neo_full_backup_last_success_timestamp_seconds`, `neo_full_backup_failures_total`).
- Avec deux serveurs, seul l'actif fait les copies. Le travail se déroule à côté des conversations, après vérification qu'il y a la place.

```bash
neo backup --send     # une copie maintenant
neo backup --list     # ce qui est sur le stockage
neo restore latest --remote --check
```

**Sur un serveur neuf**, sans aucun `config.yaml` : mettez l'accès au stockage et la clé dans l'environnement, puis

```bash
neo restore latest --from s3://mon-bucket/neo     # --endpoint, --region, --key-env au besoin
```

La clé est lue dans `NEO_BACKUP_KEY`, sauf si `--key-env` nomme une autre variable. Un fichier `.enc` téléchargé se restaure de même : `neo restore neo-….tar.gz.enc`.

**Absents de ces copies** : la base PostgreSQL (utilisez les copies du fournisseur, et restaurez-les à l'heure de la copie, que `neo restore` affiche) et les espaces de travail des agents. Une seule requête écrit une copie : elle doit rester sous 5 Go. Une personne effacée au titre du RGPD reste dans les anciennes copies jusqu'à leur expiration.

## Vérifier une archive

```bash
neo restore sauvegarde.tar.gz --check
```

L'archive est vraiment restaurée, dans un dossier temporaire jeté ensuite. Le dossier de données n'est ni lu ni écrit, et neo peut rester en marche. La commande vérifie que :

- l'archive est entière : chaque fichier annoncé est là, avec le même contenu ;
- `config.yaml` se charge ;
- la base est saine, s'ouvre avec cette version, et contient autant de conversations et de messages que le jour de la sauvegarde ;
- si elle vient d'une version antérieure, sa conversion réussit sur la copie.

Elle finit en erreur si quelque chose ne va pas : une tâche planifiée peut donc la surveiller. Il lui faut la place de l'archive décompressée dans le dossier temporaire (`TMPDIR` pour en choisir un autre). `neo backup` relit déjà sa propre archive ; `--check` ajoute la certitude sur **la copie dont vous vous servirez**, après son voyage.

| Message | Sens | Que faire |
|---|---|---|
| `the archive is cut short` | la copie ou l'envoi s'est arrêté avant la fin | recopier, comparer les tailles |
| `the archive is damaged (…)` | un fichier manque ou a changé | recopier, ou prendre la précédente |
| `the database of the archive is damaged` | elle l'était déjà au moment de la sauvegarde | prendre l'archive précédente |
| `more recent than this neo` | sauvegarde d'une version ultérieure | mettre neo à jour d'abord |
| `written before backups had a manifest` | archive de neo 1.18 ou antérieur | elle se restaure ; ce qui y manquerait ne peut pas être dit |
| `… is in use: stop neo first` | le serveur tourne encore | `sudo systemctl stop neo` |

## Restaurer

Dans cet ordre : la machine, les secrets, les données, puis les services.

1. **Installer neo**, à la version de l'archive ou à une version ultérieure ([serveur Linux](installation/vps-linux.md)). Une version antérieure refuse la base.
2. **Remettre la clé du coffre** au chemin de `vault.key_file`, avec son propriétaire et son mode (0600), ou dans `NEO_VAULT_KEY`.
3. **Vérifier l'archive** : `neo restore sauvegarde.tar.gz --check`.
4. **Arrêter neo et restaurer.**

   ```bash
   sudo systemctl stop neo
   sudo env NEO_HOME=/var/lib/neo /usr/local/bin/neo-cli restore /chemin/sauvegarde.tar.gz --force
   ```

   Avec PostgreSQL, restaurer aussi la base avec `pg_restore`, depuis un export **du même jour**.
5. **Reprendre les secrets** si l'archive ne les a pas : la commande dit lesquels, et où ils sont quand un dossier a été mis de côté.
6. **Rendre le dossier à neo, puis démarrer.**

   ```bash
   sudo chown -R neo: /var/lib/neo && sudo chmod 0700 /var/lib/neo
   sudo systemctl start neo
   ```

7. **Contrôler** : `neo doctor`, ouvrir une conversation récente, envoyer un message, regarder la page Tâches (celles qui étaient dues pendant l'arrêt), puis [vérifier l'isolation](administration/verify-isolation.md).

**Une restauration qui échoue ne change rien.** L'archive est décompressée et jugée à côté des données en service, qui ne laissent la place que si tout est bon. Si l'échange lui-même échoue, il est défait. Si la machine s'arrête à cet instant précis, rien n'est perdu : ce qui était là est dans le dossier mis de côté, ce qui arrivait dans `.restore-tmp-…`, dans le dossier de données.

## Annuler une restauration

Ce qui était là est dans `/var/lib/neo.avant-restauration-<date>`, ou dans `avant-restauration-<date>` à l'intérieur du dossier de données quand ce dossier est un volume à part (Docker, Kubernetes). Dans le premier cas :

```bash
sudo systemctl stop neo
sudo mv /var/lib/neo /var/lib/neo.rejected
sudo mv /var/lib/neo.avant-restauration-<date> /var/lib/neo
sudo systemctl start neo
```

Dans le second, écartez ce que contient le dossier de données, puis remontez d'un niveau le contenu de `avant-restauration-<date>`, fichiers commençant par un point compris.

**La limite** : les conversations écrites après la restauration restent dans le dossier que vous écartez. neo ne fusionne pas deux bases. Effacez l'ancien dossier une fois sûr de vous : il contient vos secrets.

Pour revenir à une **version** antérieure de neo, voir [Revenir en arrière](migration.md#revenir-en-arrière).

## Ce qui est testé

À chaque changement, les tests de neo font des sauvegardes et les restaurent ailleurs : entières, coupées, modifiées, incomplètes, d'une version ultérieure, sans manifeste, par-dessus des données en service. Ils convertissent une base de **chaque version antérieure**, et une dont la conversion a été coupée. La fin de cette page, restaurer puis annuler, est l'un de ces tests (`crates/cli/tests/recovery.rs`, `crates/store/tests/upgrades.rs`).

Ils ne testent ni vos archives, ni votre disque, ni votre clé : faites de temps en temps une vraie restauration sur une autre machine.
