# Installer neo avec docker compose et des clés d'accès

**Pour qui** : vous avez un serveur et un nom de domaine, mais ni Tailscale ni annuaire d'entreprise. On se connecte avec une **clé d'accès** (*passkey*) : empreinte, visage, code ou clé de sécurité. Il n'y a ni mot de passe, ni service extérieur.

```
 navigateur ──443──▶ https (Caddy) ──▶ gate : clés d'accès ──▶ serveur 127.0.0.1:9119
                                                                  │ une socket
                                                                  ▼
                                                                tools : fichiers et commandes de l'agent, sur un autre réseau
```

## Ce qu'il vous faut

- **Un serveur Linux** avec 2 Go de mémoire ou plus, et [Docker](https://docs.docker.com/engine/install/) avec compose 2.30 ou plus (`docker compose version`).
- **Un nom de domaine qui pointe vers lui**, comme `neo.example.com`. Une adresse IP ne suffit pas : les navigateurs lient une clé d'accès à un nom.
- **Les ports 80 et 443** ouverts à Internet. Ils servent à obtenir tout seul le certificat HTTPS, auprès de Let's Encrypt.
- **Une clé d'API** pour un modèle : OpenRouter ici, [n'importe quel autre](../config/providers.md) ensuite.

## Installer

1. **Prenez le fichier** dans un dossier à lui :

   ```bash
   mkdir neo && cd neo
   curl -fsSLO https://raw.githubusercontent.com/NikkoAKstd/neo/main/deploy/compose/compose.yaml
   ```

2. **Écrivez vos deux réglages** dans un fichier nommé `.env`, à côté :

   ```bash
   NEO_DOMAIN=neo.example.com
   OPENROUTER_API_KEY=sk-or-…
   ```

   Puis `chmod 600 .env` : il contient votre clé.

3. **Démarrez neo** :

   ```bash
   docker compose up -d --wait
   ```

4. **Créez votre compte.** L'adresse est dans les journaux :

   ```bash
   docker compose logs gate
   ```

   Ouvrez le lien qui finit par `#code=…`, choisissez un nom et créez votre clé d'accès. Le lien marche une fois, pendant 24 heures. Pour en avoir un nouveau : `docker compose exec gate neo-gate code`.

Ce premier compte est administrateur. **Ajoutez tout de suite une deuxième clé d'accès, sur un autre appareil** : avec une seule, la perdre vous enferme dehors.

## Vérifier que ça marche

1. `docker compose ps` montre `server`, `gate`, `https`, `tools` et `shared` en marche (`shared` ne fait que porter le réseau commun à `server` et `gate`).
2. Ouvrez `https://neo.example.com` et envoyez un message.
3. Demandez à l'agent de lancer `id` : une carte d'approbation s'affiche, puis le résultat.

## Inviter des personnes

La page de votre compte est à `https://neo.example.com/_gate/`, ou dans *Réglages*, en haut. Un administrateur peut :

- **inviter** quelqu'un : donnez son nom, puis envoyez-lui le lien. Il marche une fois, pendant 24 heures ;
- **créer un nouveau lien** pour quelqu'un qui a perdu sa clé d'accès ;
- **supprimer** quelqu'un. La personne est déconnectée en quelques secondes, pages ouvertes comprises.

| | Administrateur | Membre |
|---|---|---|
| Parler à neo, lancer des tâches | oui | oui |
| Voir les conversations des autres | oui | non |
| Réglages, clés, agents, invitations | oui | non |

Chacun y voit et y ferme ses sessions, et y ajoute ou supprime ses clés d'accès. Une session se termine après 30 jours sans usage, et dans tous les cas après 180 jours.

Pour changer le rôle de quelqu'un, supprimez-le et invitez-le de nouveau **sous le même nom** : il retrouve ses conversations. Pour la même raison, ne donnez jamais à quelqu'un d'autre le nom d'une personne partie.

Ces rôles viennent de `deployment.mode: enterprise`, déjà réglé dans `config.yaml` ([ce que cela change](../enterprise.md)). Gardez-le si vous êtes plusieurs : en mode `personal`, tout le monde serait administrateur.

## Clé d'accès perdue

Demandez un nouveau lien à un administrateur. Si vous êtes seul, sur le serveur :

```bash
docker compose exec gate neo-gate people        # qui a un compte
docker compose exec gate neo-gate link alice    # un lien qui ajoute une clé d'accès à ce compte
```

Supprimez ensuite la clé perdue depuis la page de votre compte : cela ferme aussi les sessions qu'elle a ouvertes.

## Le terminal

```bash
docker compose exec server neo
```

`neo --server` depuis une autre machine ne marche pas encore avec ce mode.

## Ce que l'agent peut faire

Ses commandes et ses fichiers sont dans le conteneur `tools` : un autre compte, un autre réseau, rien des données ni des clés de neo. Par défaut, ses commandes n'atteignent **aucun réseau**. Pour autoriser quelques hôtes, dans `.env` :

```bash
NEO_TOOLS_NETWORK=allowlist
NEO_TOOLS_ARGS=--network-allow @registries --network-allow github.com
```

Puis `docker compose up -d`. `@registries` désigne les registres de paquets ([détails](../administration/network-and-packages.md)).

| Par rapport au [serveur Linux](vps-linux.md) | docker compose |
|---|---|
| Chaque commande isolée, avec ses limites | pareil |
| Commandes sur un serveur sans cgroup v2 | refusées ; les fichiers marchent |
| Mémoire des commandes de l'agent | 2 Go en tout, `NEO_TOOLS_MEMORY` pour en changer |
| Un compte par agent, commandes sous root, dossiers du serveur | non |
| Serveurs MCP lancés par neo (`npx`, `uvx`) | non ; ceux qu'on joint par une adresse marchent |
| Webhooks reçus, Teams, `/v1` pour d'autres programmes | non : tout demande une clé d'accès |

Le conteneur `tools` démarre avec un droit étendu, `SYS_ADMIN`, nécessaire pour isoler chaque commande. Il l'abandonne avant de lancer quoi que ce soit de l'agent. Il n'est jamais `privileged`. Détails : [modèle de menace](../contributing/security/threat-model-passkeys.md).

## Changer les réglages

- **Dans l'interface web**, *Réglages*, ou avec `docker compose exec server neo config set …`.
- **D'autres clés** (Anthropic, GitHub…) : une ligne `NOM=valeur` pour chacune dans un fichier nommé `server.env`, à côté de `compose.yaml`, puis `docker compose up -d`.
- **Le domaine** : en changer rend toutes les clés d'accès inutiles, car elles sont liées au nom. Changez `.env`, lancez `docker compose up -d`, puis créez un lien pour chaque personne avec `neo-gate link`.

## Mettre à jour

```bash
docker compose pull && docker compose up -d --wait
```

Personne n'a à se reconnecter. Pour rester sur une version donnée, écrivez-la dans `.env` : `NEO_IMAGE=ghcr.io/nikkoakstd/neo:X.Y.Z`.

## Sauvegarder

Deux choses à garder, **toutes deux secrètes** : les données de neo, et les comptes.

```bash
docker compose exec server neo backup -o /data/neo.tar.gz --with-secrets
docker compose cp server:/data/neo.tar.gz . && docker compose exec server rm /data/neo.tar.gz
docker compose stop gate
docker compose cp gate:/var/lib/neo-gate comptes-gate
docker compose start gate
```

Les comptes ne contiennent que des clés publiques : personne ne peut se connecter avec. Restaurer les données de neo : [récupération](../recovery.md).

## Désinstaller

`docker compose down` arrête neo et garde tout. `docker compose down -v` **supprime aussi les conversations, les clés et les comptes**.

## Quand quelque chose ne va pas

| Ce que vous voyez | Que faire |
|---|---|
| Le navigateur met en garde sur le certificat | le domaine ne pointe pas encore vers ce serveur, ou le port 80 est fermé : `docker compose logs https` |
| « neo answers at … only » | vous êtes venu par l'adresse IP ou un autre nom : prenez celui de `NEO_DOMAIN` |
| `NEO_GATE_ORIGIN=…` dans les journaux de `gate` | `NEO_DOMAIN` doit être un nom en minuscules, sans `https://` ni chemin |
| « Cette clé d'accès n'est pas acceptée ici » | elle a été supprimée, ou créée pour un autre domaine : demandez un nouveau lien |
| « neo is starting, or stopped » | `docker compose logs server` |
| `neo-gate` n'affiche aucun lien | le premier compte existe : `docker compose exec gate neo-gate people` |
