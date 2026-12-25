# Donner à l'agent un dossier du serveur

Par défaut, l'agent ne voit que son espace de travail. Cette page explique comment lui ouvrir un dossier de la machine, par exemple `/srv/projects`, en lecture seule ou en écriture.

Il faut le déclarer **deux fois** : une fois pour le démon d'outils (compte root), une fois pour le serveur (`config.yaml`). L'agent ne peut modifier ni l'un ni l'autre. Un dossier ainsi déclaré s'appelle une *racine*.

## 1. Choisir le dossier

- Un **nom** court : `projects`. L'agent écrit alors `@projects/…`.
- Un **chemin** absolu.
- Un **mode** : `ro` (lecture seule, conseillé) ou `rw` (écriture).

Sont refusés : `/`, `/home` lui-même, les dossiers du système et ceux de neo (`/etc`, `/proc`, `/run`, `/var/lib/neo-*`…), et deux racines l'une dans l'autre. Maximum : 16 racines.

> **Évitez les dossiers qui contiennent des secrets.** Les outils de fichiers refusent d'ouvrir les clés, les `.env`, les bases et `.git/config`. Les **commandes**, elles, n'ont pas ce filtre : voir l'étape 3 pour masquer ces fichiers.

## 2. Déclarer le dossier au démon

Depuis le dossier de l'archive (`~/neo`) :

```bash
sudo ./install.sh update --tools-root projects:ro:/srv/projects
# plusieurs dossiers : répétez l'option
sudo ./install.sh update --tools-root projects:ro:/srv/projects --tools-root scratch:rw:/srv/scratch
```

Le script écrit `/etc/neo/tools-roots` et le réglage systemd qui rend le dossier visible au démon. Puis il affiche les lignes à ajouter à `config.yaml` (étape 4).

Le fichier `/etc/neo/tools-roots` doit appartenir à root et n'être modifiable par personne d'autre. Sinon le démon l'ignore en entier, avec un avertissement dans son journal. Exemple à la main : `deploy/neo-tools.service.d/roots.conf.example`.

## 3. Droits

Le compte `neo-tools` doit pouvoir lire le dossier. Donnez-lui ce droit, à lui seul :

```bash
sudo setfacl -R -m u:neo-tools:rX /srv/projects            # lecture
sudo setfacl -R -m u:neo-tools:rwX /srv/scratch            # écriture
sudo setfacl -R -d -m u:neo-tools:rwX /srv/scratch         # et pour les futurs fichiers
```

N'ouvrez jamais le dossier à « tous ». Les fichiers créés par l'agent appartiennent à `neo-tools`.

Pour masquer un fichier secret aux commandes aussi, ajoutez par `sudo systemctl edit neo-tools` :

```ini
[Service]
InaccessiblePaths=-/srv/projects/app/.env
```

## 4. Déclarer le dossier au serveur

Ajoutez à `/var/lib/neo/config.yaml` les lignes affichées à l'étape 2 :

```yaml
tools:
  roots:
    - { name: projects, path: /srv/projects, mode: ro }
```

Puis redémarrez les deux services, qui ne lisent ces listes qu'au démarrage :

```bash
sudo systemctl restart neo-tools neo
```

## 5. Vérifier

```bash
sudo scripts/verify-isolation.sh 22 23 24 25
journalctl -u neo-tools -n 50
```

- 23 à 25 contrôlent la lecture seule, les tentatives de sortie du dossier et les fichiers sensibles. Le critère 22 (« aucune racine ») est sauté, c'est normal.
- Une ligne « root `x` is `ro` but its mount is writable » dans le journal signifie que la lecture seule n'est pas tenue pour les commandes : relancez l'étape 2.
- Dans l'interface, un projet peut maintenant prendre pour dossier `/host/projects/…` ; ses conversations y travaillent. Une conversation sans ce réglage garde l'espace de travail habituel.

## 6. Changer ou retirer

Le nom et le chemin doivent être identiques des deux côtés. Une racine absente d'un côté n'est pas proposée ; si les modes diffèrent, le plus strict s'applique. Après un changement, redémarrez les deux services.

```bash
sudo ./install.sh update --clear-tools-roots    # retire toutes les racines du démon
```

Retirez aussi `tools.roots` de `config.yaml`.

Si vous avez remplacé vous-même la ligne `ExecStart=` du service, gardez-y `--roots-file`.

Analyse de sécurité : [modèle de menace des dossiers de l'hôte](../contributing/security/threat-model-host-folders.md).
