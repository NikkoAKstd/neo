# Kubernetes : où tournent les commandes de l'agent

Par défaut, les commandes de l'agent tournent dans un conteneur du pod de neo. Le chart sait aussi les lancer **dans d'autres pods** : un pour tous, un par profil, ou un par sous-agent. C'est un réglage, `tools.mode` ; sans lui, rien ne change.

Partez d'une installation où les [outils sont activés](kubernetes-options.md#activer-les-outils) : tout ce que dit cette page (mémoire, réseau, cgroup v2, espace de noms privilégié) reste vrai dans les quatre modes.

## Choisir un mode

| `tools.mode` | Où tournent les commandes | À choisir quand |
|---|---|---|
| `sidecar` (défaut) | un conteneur du pod de neo | un serveur, quelques personnes : le plus simple et le plus léger |
| `separate` | un autre pod | une grosse compilation ne doit pas peser sur neo, ou le pod de neo ne doit avoir aucun droit particulier |
| `profiles` | un pod et un volume par profil de la liste | plusieurs équipes ou projets ne doivent partager ni fichiers, ni mémoire, ni disque |
| `agents` | comme `separate` ou `profiles`, plus un pod temporaire par sous-agent | beaucoup de gros sous-agents en parallèle, sur un cluster qui a de la mémoire à revendre |

Sur un seul VPS de 8 Go, `sidecar` ou `separate` suffit. `agents` prend tout son intérêt avec plusieurs nœuds.

Changer de mode est un `helm upgrade` : les fichiers de l'agent (volume `neo-tools-work`) sont gardés, et `config.yaml` ne change pas. Les commandes en cours sont interrompues.

Ces modes demandent une version de neo **postérieure à la 1.21.1**, chart et image.

## Un pod à part

```yaml
tools:
  enabled: true
  mode: separate
```

```
 pod neo                                              pod neo-tools
 serveur ─▶ /run/neo/tools.sock ─▶ link ═══ TLS ═══▶ link ─▶ tools (les commandes)
```

Le pod de neo n'a alors aucun droit particulier : seul `neo-tools` a besoin du démarrage privilégié décrit dans [Activer les outils](kubernetes-options.md#activer-les-outils). Les deux conteneurs `link` sont minuscules (16 Mio). Si le pod d'outils redémarre, neo se reconnecte tout seul.

## Un pod par profil

```yaml
tools:
  enabled: true
  mode: profiles
  profiles: [dev, juridique]
```

- Chaque [profil](../administration/isolated-tools.md#6-un-démon-doutils-par-profil) de la liste a son pod (`neo-tools-dev`) et son volume (`neo-tools-work-dev`), chacun avec la taille et la mémoire réglées sous `tools`. Le profil `default` a toujours les siens, `neo-tools`.
- **Un profil absent de la liste n'a pas d'outils** : ses commandes sont refusées avec un message qui nomme `tools.profiles`. Ajoutez-le à la liste, puis `helm upgrade`.
- Noms : `a-z`, `0-9` et `-`, 20 caractères au plus.
- **En venant d'un autre mode**, les fichiers de ces profils restent dans `neo-tools-work` ; leur nouveau volume est vide au départ. Poussez ou copiez d'abord ce qui compte.
- Un profil retiré de la liste perd son pod ; son volume est gardé.

## Un pod par sous-agent

```yaml
tools:
  enabled: true
  mode: agents
  # profiles: [dev]      # facultatif : aussi un pod par profil
  agents:
    max: 3               # pods en même temps
    resources:           # sinon celles de `tools.resources`
      requests: { cpu: 100m, memory: 256Mi }
      limits: { memory: 2Gi }
```

Quand l'agent [délègue](../config.md#delegation--sous-agents) des tâches, chaque sous-agent reçoit son pod à son premier appel d'outil, et ce pod est retiré quand il a fini. La conversation elle-même garde le pod `neo-tools`.

- **Les fichiers sont les mêmes** que ceux de la conversation : un sous-agent travaille sur le même volume. Ce qu'il laisse dans `/tmp`, ou en arrière-plan, disparaît avec son pod.
- **Comptez la mémoire** : `max` fois la limite. Quand toutes les places sont prises, le sous-agent suivant attend jusqu'à 5 minutes, puis ses outils sont refusés avec la raison.
- **Comptez quelques secondes** pour le démarrage d'un pod, davantage la première fois sur un nœud (l'image doit y être téléchargée). Un pod qui ne peut pas démarrer (plus de mémoire, par exemple) dit pourquoi dans la conversation.
- **Sur plusieurs nœuds** : un volume `ReadWriteOnce` n'est monté que sur un nœud, les pods des sous-agents restent donc sur celui-là. Avec une classe de stockage qui le permet, mettez `workspace: {accessMode: ReadWriteMany, className: ...}` **dès l'installation** : les pods se répartissent alors sur les nœuds.

Ce mode donne à neo un droit sur le cluster : créer et supprimer des pods dans son espace de noms. Il est étroit :

- seul le conteneur `agents` l'a, pas le serveur : celui-ci peut seulement dire pour quel profil, jamais quelle image ni quelle commande ;
- le cluster lui-même refuse tout autre pod que celui prévu par le chart (`ValidatingAdmissionPolicy`). L'installer demande le droit de créer de telles politiques ; sans lui, mettez `agents: {admissionPolicy: false}` ;
- un pod oublié est retiré avec le pod de neo, et s'arrête de lui-même au bout de 4 h 30.

## La liaison entre les pods

Elle est chiffrée, et chaque bout prouve qui il est avec un certificat créé à l'installation (Secrets `neo-link-tools` et `neo-link-server`, valables dix ans). La clé d'un pod d'outils n'en ouvre pas un autre. Les commandes ne voient ni les clés ni la liaison.

- **Argo CD, Flux, `helm template`** : ils tireraient de nouvelles clés à chaque fois. Fournissez vos propres Secrets, avec `tls.crt`, `tls.key` et `ca.crt` (l'autorité de l'**autre** bout) ; le certificat des outils doit porter le nom `neo-tools` :

  ```yaml
  tools:
    link: { toolsSecret: mes-cles-outils, serverSecret: mes-cles-serveur }
  ```

- **De nouvelles clés** : supprimez les deux Secrets, lancez `helm upgrade`, puis `kubectl -n neo rollout restart deploy`.
- Une `NetworkPolicy` ne laisse entrer que le pod de neo, et ne laisse rien sortir quand les commandes n'ont pas de réseau. K3s l'applique ; certains réseaux de cluster, non.

## Vérifier

```bash
kubectl -n neo get pods                                   # neo, neo-tools…, et neo-agent-… pendant une délégation
kubectl -n neo logs deploy/neo-tools -c tools             # des commandes refusées ? la raison est là
kubectl -n neo logs deploy/neo -c agents                  # un pod de sous-agent qui n'a pas démarré
```

Demandez ensuite à l'agent de lancer `cat /etc/hostname` : il répond par le nom du pod où tournent ses commandes.
