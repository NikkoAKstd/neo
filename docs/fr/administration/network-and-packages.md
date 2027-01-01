# Réseau des commandes et installation de paquets

Cette page règle ce que les **commandes** de l'agent (`shell_exec`, `execute_code`) peuvent joindre sur Internet, et si elles peuvent installer des paquets.

Par défaut, l'Internet public est ouvert (jamais votre réseau privé) et l'installation de paquets est refusée. Dès que l'agent lit des contenus que vous ne maîtrisez pas (pages web, courriels, dépôts inconnus), limitez le réseau : cela réduit ce qu'une consigne piégée peut faire sortir.

## 1. Choisir le mode

| Mode | Les commandes joignent | Pour quoi |
|---|---|---|
| `open` (défaut) | tout l'Internet public | confort maximal, fuite de données possible |
| `allowlist` | seulement les hôtes choisis | **conseillé** : installer des paquets, appeler une API précise |
| `deny` | rien | l'agent n'a besoin que de vos fichiers |

`web_fetch` et `web_search` continuent de marcher dans tous les modes : le démon les exécute lui-même, avec son propre filtre.

`allowlist` et `deny` demandent les *espaces de noms utilisateur* du noyau, qui isolent le réseau de chaque commande :

```bash
sysctl user.max_user_namespaces     # doit être supérieur à 0
```

Sur Debian, `kernel.unprivileged_userns_clone` doit valoir 1. Si le noyau les refuse, la commande est **refusée**, jamais lancée sans isolation. L'installateur les autorise déjà au démon, dans tous les modes, parce que le mode Code et le panneau Git lancent leur propre git sans réseau. Leur usage élargit un peu la surface du noyau exposée aux commandes ; si vous ne le voulez pas, restez en `open` avec `--tools-namespaces deny` (sans mode Code), ou `deploy/neo-tools.service.d/network-offline.conf.example` coupe le réseau du démon entier, `web_fetch` compris.

## 2. Régler le démon

Depuis le dossier de l'archive (`~/neo`) :

```bash
# seulement les registres de paquets (PyPI, npm, crates.io), et GitHub
sudo ./install.sh update --tools-network allowlist --tools-network-allow @registries --tools-network-allow github.com

# aucun réseau
sudo ./install.sh update --tools-network deny
```

`@pypi`, `@npm`, `@crates` et `@registries` sont des listes toutes faites. Sinon, donnez un nom d'hôte exact, avec un port si ce n'est pas 443. `github.com` n'est pas dans `@registries` : on peut y prendre n'importe quel code.

Le script écrit `/etc/neo/tools-network`. Ce fichier doit appartenir à root et n'être modifiable par personne d'autre ; sinon le démon l'ignore et passe en `deny`.

Ne retirez pas `IPAddressAllow=127.0.0.53/32` du service : c'est par cette adresse que passent les connexions autorisées.

## 3. Régler le serveur

Ajoutez à `/var/lib/neo/config.yaml` les lignes affichées par le script :

```yaml
tools:
  network:
    mode: allowlist
    allow: ["@registries", "github.com"]
  packages: approve     # facultatif : une carte à chaque installation ; défaut : deny
```

`packages: approve` demande un registre joignable (mode `open`, ou `allowlist` avec un registre) ; sinon le serveur refuse la configuration au démarrage.

```bash
sudo systemctl daemon-reload && sudo systemctl restart neo-tools neo
```

## Services internes (registre, serveur Git ou API privés)

Les agents n'atteignent aucune adresse privée, même pour un hôte listé. Pour ouvrir **un service**, déclarez son nom exact, son port et la plage privée où il doit se résoudre. Des deux côtés, comme toujours :

```bash
sudo ./install.sh update --tools-network allowlist \
  --tools-network-internal "nexus.corp.internal:443 10.20.0.5/32" \
  --tools-network-internal "git.corp.internal:443 10.20.0.6/32"
```

```yaml
tools:
  network:
    mode: allowlist
    internal: ["nexus.corp.internal:443 10.20.0.5/32", "git.corp.internal:443 10.20.0.6/32"]
  packages: approve
registries:
  npm: "https://nexus.corp.internal/repository/npm/"
  pypi: "https://nexus.corp.internal/repository/pypi/simple"
```

- En mode `allowlist` seulement. La plage est dans `10/8`, `172.16/12`, `192.168/16` ou `fc00::/7`, en `/16` (IPv6 : `/48`) ou plus étroit ; préférez `/32`.
- Toutes les adresses du nom doivent être dans la plage, à chaque demande : une réponse DNS qui change est refusée. Le loopback, les métadonnées cloud, le tailnet et la machine de neo restent refusés, comme tout autre port ou hôte de la plage.
- Vaut pour les commandes de l'agent et les outils HTTP déclarés. `web_fetch`, le navigateur de l'agent et les **serveurs MCP locaux** n'atteignent toujours aucune adresse privée.
- L'installeur ouvre les plages dans le filtre IP du démon d'outils (`IPAddressAllow=`). Avec le chart Helm, réglez `tools.network.internal` dans les valeurs.
- Chaque profil d'agent peut avoir sa propre liste dans son `tools.network`.
- Un certificat signé par l'autorité de votre entreprise : `registries.ca_file`, et le magasin de confiance du système pour les autres outils.
- `neo doctor --network` essaie chaque service et dit si le nom, la plage ou le pare-feu l'arrête.

## 4. Vérifier

```bash
sudo scripts/verify-isolation.sh 26 27 28 29 30 2 14
```

Un message « échec fermé » signifie que le service ou le noyau refuse l'isolation : les commandes sont alors bloquées. Relancez l'étape 2 ou changez de mode.

Puis dans une conversation :

- demandez `pip install requests` : refusé sans carte avec `deny`, carte « une fois / refuser » avec `approve` ;
- `apt install` est toujours refusé ;
- `python3 -m venv .venv && .venv/bin/pip install requests` installe dans l'espace de travail. Sans environnement virtuel, l'installation échoue : le système est en lecture seule.

Les refus se lisent dans `journalctl -u neo-tools` (`proxy refused hôte:port`).

## 5. Changer ou revenir au défaut

La limite effective est la plus stricte des deux déclarations. Pour élargir, changez **les deux**, puis redémarrez les deux services.

```bash
sudo ./install.sh update --clear-tools-network    # retour au mode open
```

Retirez aussi `tools.network` de `config.yaml`. Si vous avez remplacé vous-même la ligne `ExecStart=` du service, gardez-y `--network-file`.

Analyse de sécurité : [modèle de menace du réseau et des paquets](../contributing/security/threat-model-network-packages.md).
