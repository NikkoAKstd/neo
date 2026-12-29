# Installer neo dans Docker Sandboxes (Mac, Windows, Linux)

**Pour qui** : vous voulez neo sur votre poste, avec l'interface web, le terminal, votre éditeur **et** les outils isolés de l'agent. Sur un Mac, c'est le seul moyen d'avoir ces outils : ils demandent un noyau Linux.

[Docker Sandboxes](https://docs.docker.com/sandboxes/) (`sbx`) fait tourner un agent dans une petite machine virtuelle, avec son propre système de fichiers et un pare-feu tenu par votre poste.

> **À savoir.** Le kit tourne avec `sbx` sur un Mac. Tous les points n'y ont pas été vérifiés : voir [ce qui a été essayé](#ce-qui-a-été-essayé-et-ce-qui-ne-la-pas-été).

```
 votre Mac                                          sandbox « neo » (microVM)
 navigateur   http://localhost:4180  ── port ──▶    page de connexion :4180 ─▶ serveur 127.0.0.1:9119
 terminal     sbx exec -it neo neo  ───────────▶    la CLI, mêmes sessions que la WebUI
 Zed          sbx exec -i neo neo acp  ────────▶    la CLI, protocole ACP
 clé OpenRouter (trousseau de Docker)  ─ proxy ─▶   Neo ne voit qu'un substitut
 ~/mon-projet  ◀────── même dossier, même chemin ─▶ racine « projet » des outils
```

## Ce qu'il vous faut

- [`sbx`](https://docs.docker.com/sandboxes-cli/install/) 0.47 ou plus. Sur un Mac : `brew trust docker/tap && brew install docker/tap/sbx`, puis `sbx login`.
- Une clé OpenRouter.

Rien à cloner ni à compiler : chaque version stable publie le kit, prêt à lancer, pour Apple Silicon et Intel ([`ghcr.io/nikkoakstd/neo-sandbox`](https://github.com/nikkoakstd/neo/pkgs/container/neo-sandbox)). Pour lancer un neo que vous avez modifié : [construire le kit soi-même](#construire-le-kit-soi-même).

## Installer

1. **Autorisez la source du kit**, une seule fois. `sbx` ne prend de kits que sur Docker Hub tant que vous n'ajoutez pas une autre source :

   ```bash
   sbx settings set kit.allowedSources '["docker.io/","ghcr.io/nikkoakstd/"]'
   ```

   Cette valeur remplace toute la liste : si vous avez déjà autorisé d'autres sources (`sbx settings get kit.allowedSources`), gardez-les dedans.

2. **Donnez vos clés à Docker.** Elles restent sur votre poste, neo n'en voit qu'un substitut :

   ```bash
   sbx secret set openrouter
   sbx secret set github            # facultatif : mode Code sur GitHub (GitLab n'est pas prévu dans ce kit)
   ```

3. **Lancez le sandbox** avec le dossier de votre projet :

   ```bash
   sbx run -d --pull always --name neo --publish 4180:4180 ghcr.io/nikkoakstd/neo-sandbox:latest ~/mon-projet
   ```

   `sbx` montre ce que le kit demande et attend votre accord : les clés, les hôtes joignables, le volume, et un droit élevé **dans la machine virtuelle** (`privileged`). Ce droit sert à isoler chaque commande de l'agent ; si vous le refusez, tout marche sauf les commandes.

4. **Créez le mot de passe** de la page web, affiché une seule fois :

   ```bash
   sbx exec -u root neo neo-sandbox password
   ```

   Le navigateur reste ensuite connecté un an. Seul sur votre poste ? Vous pouvez aussi [vous passer de mot de passe](#sans-mot-de-passe).

Le dossier donné à l'étape 3 est partagé **en écriture**. Donnez un projet, pas votre dossier personnel. Il n'y a qu'un dossier par sandbox ; pour en changer, `sbx rm neo`, puis la même commande avec l'autre dossier.

## Vérifier que ça marche

1. `sbx exec -u root neo neo-sandbox status` montre les trois services en marche.
2. Ouvrez <http://localhost:4180>, entrez le mot de passe (s'il y en a un) et envoyez un message.
3. Demandez à l'agent de lancer `id` : une carte d'approbation s'affiche, puis le résultat.

## Sans mot de passe

Pour un seul utilisateur, sur son propre poste :

```bash
sbx exec -u root neo neo-sandbox password --off
```

<http://localhost:4180> s'ouvre alors directement. Le choix est gardé dans le volume. Pour revenir : `neo-sandbox password`, qui crée un nouveau mot de passe.

Ce que vous abandonnez :

- **Tout programme de votre poste peut piloter neo**, donc lire et modifier votre projet. Les conteneurs qui le joignent par `host.docker.internal` aussi, et un autre compte du même ordinateur.
- **Gardez le port publié sur votre seul poste** (`--publish 4180:4180`, comme plus haut). Ne le publiez jamais sur votre réseau : qui atteint le port entre.
- Les sites web ouverts dans votre navigateur restent dehors : la page ne répond qu'à `localhost`, `127.0.0.1` ou `[::1]`, et refuse une requête venue d'un autre site. Les commandes de l'agent ne l'atteignent pas non plus.

Pour servir neo sous un nom, derrière un proxy ou un Ingress, utilisez [une connexion unique](#un-vrai-nom-et-un-sso-ingress) : sans mot de passe, tout autre nom est refusé. Ce mode n'a pas encore été essayé avec `sbx`.

## S'en servir

**Navigateur** : <http://localhost:4180>. Le port n'est ouvert que sur votre poste.

**Terminal** : `sbx exec -it neo neo`, ou `sbx exec -it neo neo -q "…"`. Les options sont celles de
[la CLI](../cli.md#options-neo-et-neo-chat).

**Zed** : dans `settings.json` (`agent: open settings`, puis External Agents, Add Custom Agent) :

```json
{
  "agent_servers": {
    "Neo": {
      "type": "custom",
      "command": "/opt/homebrew/bin/sbx",
      "args": ["exec", "-i", "neo", "neo", "acp"]
    }
  }
}
```

Ouvrez dans Zed le dossier donné à `sbx run` : il a le même chemin des deux côtés, l'agent travaille donc sur les fichiers que
vous voyez. Ce qui est pris en charge et ce qui ne l'est pas : [`docs/fr/editors.md`](../editors.md).

Ce n'est pas une extension Zed, et c'est voulu : Zed a [abandonné les extensions d'agent](https://zed.dev/docs/extensions/agent-servers.html)
depuis sa version 1.5.0, au profit du [registre ACP](https://agentclientprotocol.com/registry). Neo n'y est pas encore
publié (la fiche est prête, voir [`docs/fr/editors.md`](../editors.md#registre-acp)).

## Mettre à jour

Ni `neo update` ni l'interface web ne peuvent mettre à jour un sandbox : l'interface annonce la nouvelle version et le dit. Sur votre poste, supprimez le sandbox et relancez-le depuis le dernier kit :

```bash
sbx rm neo
sbx run -d --pull always --name neo --publish 4180:4180 ghcr.io/nikkoakstd/neo-sandbox:latest ~/mon-projet
```

- **Gardez le même nom**, `neo` : le volume, donc vos conversations et vos réglages, est repris.
- **Gardez `sbx rm neo`** : avec le nom d'un sandbox existant, `sbx run` le relance tel quel.
- **Gardez `--pull always`** : sans lui, `sbx` peut reprendre le `latest` qu'il a déjà téléchargé.

## Revenir en arrière

Il n'y a pas de commande dédiée. Faites une sauvegarde avant de mettre à jour :

```bash
sbx exec -u root neo neo backup -o /tmp/neo.tar.gz --with-secrets
sbx exec -u root neo cat /tmp/neo.tar.gz > neo.tar.gz      # contient vos clés
```

Puis, pour revenir, refaites les étapes de la mise à jour avec le numéro de l'ancienne version au lieu de `latest` : `ghcr.io/nikkoakstd/neo-sandbox:X.Y.Z`. Les kits publiés commencent à la 1.15.0. Une version plus ancienne refuse une base déjà convertie : il faut alors repartir d'un volume vide et restaurer la sauvegarde.

## Désinstaller

```bash
sbx rm neo
sbx volume ls --sandbox neo      # ce qui reste : vos conversations et vos réglages
```

Votre projet, sur votre poste, n'est pas touché. Le volume restant se supprime avec les commandes `sbx volume` (voir leur aide). Retirez aussi les clés données à l'étape 2.

## Un vrai nom et un SSO (Ingress)

Sur votre seul poste, le port publié suffit : il n'y a pas besoin d'Ingress. Pour servir Neo sous un nom, en HTTPS, avec la
connexion de votre fournisseur d'identité, la page de connexion passe du mot de passe à OIDC, avec les mêmes variables que la
[installation Kubernetes + SSO](kubernetes-sso.md#recettes-par-fournisseur-ssoenv) :

```bash
curl -fsSL https://raw.githubusercontent.com/nikkoakstd/neo/main/deploy/docker-sandbox/sso.env.example -o sso.env     # à remplir
sbx exec -i -u root neo neo-sandbox sso vous@example.com < sso.env
```

Seules les adresses données en argument sont admises. Le proxy HTTPS (Ingress, Caddy, `tailscale serve`…) tourne sur le poste et
vise `http://127.0.0.1:4180`. Si c'est l'Ingress du Kubernetes de Docker Desktop, il joint le poste par `host.docker.internal` :

```yaml
apiVersion: v1
kind: Service
metadata: { name: neo }
spec: { type: ExternalName, externalName: host.docker.internal, ports: [{ port: 4180 }] }
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: neo
  annotations: { nginx.ingress.kubernetes.io/proxy-read-timeout: "3600", nginx.ingress.kubernetes.io/proxy-body-size: 64m }
spec:
  ingressClassName: nginx
  tls: [{ hosts: [neo.example.com], secretName: neo-tls }]
  rules:
    - host: neo.example.com
      http: { paths: [{ path: /, pathType: Prefix, backend: { service: { name: neo, port: { number: 4180 } } } }] }
```

Autorisez aussi l'hôte du fournisseur d'identité : `sbx policy allow network login.example.com`.

## Réseau

Deux filtres, et il faut l'accord des deux :

- **celui de Docker**, pour tout le sandbox : `sbx policy ls`, `sbx policy allow network HÔTE`. Une recherche web, un autre
  fournisseur de modèles ou un serveur MCP demandent leur hôte ici ;
- **celui de Neo**, pour les commandes de l'agent seulement : `sbx exec -u root neo neo-sandbox network HÔTE`. Au départ :
  les registres npm, PyPI et crates.io, et `github.com`. Les commandes n'atteignent jamais le serveur Neo, qui croit
  l'identité que lui donne la page de connexion.

Le proxy de Docker déchiffre les requêtes où il met une clé, et présente alors son propre certificat. Neo l'accepte parce
qu'il lit les autorités de certification du système, en plus de celles qu'il embarque (depuis la version 0.61.0).

## Où sont les choses

| Quoi | Où | `sbx stop` | `sbx rm`, puis même nom |
|---|---|---|---|
| Sessions, réglages, coffre, mot de passe | volume `/var/lib/neo` | gardé | gardé |
| Votre projet | votre Mac | gardé | gardé |
| Espaces privés des sessions sans projet, paquets installés à la main | disque du sandbox | gardé | perdu |

La clé du coffre est créée au premier démarrage et rangée dans le même volume, lisible du serveur seul : le chiffrement protège
une sauvegarde de la base, pas d'une copie du volume entier. `sbx volume ls --sandbox neo` liste ce qui reste après une
suppression.

Trois comptes se partagent le sandbox : le serveur, les commandes de l'agent, et vous (`agent`). Les commandes ne lisent ni les
données du serveur ni son environnement. Quand leur compte n'a pas le droit d'écrire dans votre projet, elles prennent celui
d'`agent` : vos fichiers gardent leurs droits, mais une commande peut alors modifier le dossier personnel d'`agent` dans le
sandbox (`/home/agent`, vide au départ). N'y rangez rien de secret.

## En cas de problème

```bash
sbx exec -u root neo neo-sandbox status      # les trois services, et le mode de connexion
sbx exec -u root neo neo-sandbox logs        # leurs journaux
sbx policy log neo                           # ce que le pare-feu de Docker a refusé
```

- **L'agent n'a pas de shell** : `neo-sandbox logs` parle de cgroup. Le droit `privileged` a été refusé ; recréez le sandbox.
- **Une commande est tuée faute de mémoire** : les commandes de l'agent se partagent les trois quarts de la mémoire du
  sandbox, et une commande reçoit la moitié de cette part. [Choisissez les limites vous-même](../administration/isolated-tools.md#plus-de-mémoire-pour-les-commandes),
  ou donnez plus de mémoire au sandbox.
- **Zed ne trouve pas `sbx`** : donnez son chemin complet (`which sbx`).

## Construire le kit soi-même

Pour un neo que vous avez modifié, ou une version sans kit publié (une préversion `X.Y.Z-rc.N`, ou une version d'avant la 1.15.0). Il faut Docker Desktop et une copie du dépôt ; neo est compilé pour votre machine, ce qui est long la première fois :

```bash
git clone https://github.com/nikkoakstd/neo && cd neo
scripts/docker-sandbox.sh        # résultat : dist/docker-sandbox/neo
sbx run -d --name neo --publish 4180:4180 ./dist/docker-sandbox/neo ~/mon-projet
```

Le reste ne change pas ; l'étape 1 de l'installation est inutile. Pour mettre à jour : `git pull`, `scripts/docker-sandbox.sh`, `sbx rm neo`, puis le même `sbx run`.

Si la compilation manque de mémoire (`rustc` tué, sur une machine de 8 Go) : `scripts/docker-sandbox.sh -- --build-arg CARGO_BUILD_JOBS=1`.

## Venir de Hermes-rust

Avant la version 1.0, le kit et le sandbox s'appelaient `hermes`, et le volume `/var/lib/hermes`. Le nouveau kit crée un
sandbox `neo` avec un volume vide : on y recopie une sauvegarde et la clé du coffre, puis on garde l'ancien sandbox le temps de
vérifier.

```bash
# dans l'ancien
sbx exec -u root hermes hermes backup -o /tmp/reprise.tar.gz --with-secrets
sbx exec -u root hermes cat /tmp/reprise.tar.gz > reprise.tar.gz
sbx exec -u root hermes cat /var/lib/hermes/keys/vault.key > vault.key

# dans le nouveau (créé comme plus haut)
sbx exec -i -u root neo sh -c 'cat > /var/lib/neo/keys/vault.key' < vault.key
sbx exec -i -u root neo sh -c 'cat > /tmp/reprise.tar.gz' < reprise.tar.gz
sbx exec -u root neo neo restore /tmp/reprise.tar.gz --force
sbx exec -u root neo neo-sandbox restart
rm reprise.tar.gz vault.key        # ces deux fichiers contiennent vos clés
```

Le mot de passe de la page web est à refaire (`neo-sandbox password`), ainsi que la connexion SSO et les hôtes ajoutés avec
`neo-sandbox network`. Dans Zed, la commande devient `sbx exec -i neo neo acp`. Cette procédure n'a pas été essayée avec `sbx`.

## Ce qui a été essayé, et ce qui ne l'a pas été

Le kit a été construit avec le constructeur de Docker (`docker/sandbox-kit:3`, qui valide `neo.yaml`), puis son système de
fichiers lancé dans une machine virtuelle Linux x86-64 avec les droits et les cgroups d'un conteneur privilégié : services,
connexion par mot de passe dans un vrai navigateur, CLI, `neo acp`, commandes confinées, écriture dans un projet partagé.

**Il a depuis tourné avec `sbx` sur un Mac, et fonctionne.** Ces points n'y ont pas été vérifiés un par un : l'injection de la
clé par le proxy de Docker, le droit `privileged` et les cgroups dans la microVM, les droits d'écriture sur le dossier partagé, et
Zed. `neo-sandbox status` et `logs` disent où regarder.

Le mode sans mot de passe n'a été essayé que hors de `sbx`. Du kit publié, c'est l'image qui a été vérifiée : publique, pour les deux architectures. La connexion par un fournisseur d'identité n'a été suivie que jusqu'à la
redirection vers lui.

## Et ensuite

- [Configurer les modèles et les budgets](../config.md)
- [L'interface web](../web.md), [la ligne de commande](../cli.md), [les éditeurs](../editors.md)
- [Dépannage](../troubleshooting.md)
