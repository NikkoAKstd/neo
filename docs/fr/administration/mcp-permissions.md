# Droits des serveurs et des outils MCP

Ce qu'un serveur MCP et ses outils peuvent faire est écrit dans la configuration, jamais dans ce que le serveur dit de lui-même : ses descriptions et ses indications (`readOnlyHint`…) sont affichées, elles n'accordent rien. Cette page est le modèle complet : ce qui est accordé par défaut, ce qui l'emporte quand deux règles se contredisent, et comment retirer un droit.

**Réglages › MCP › Droits effectifs**, sous chaque serveur, montre le résultat et la clé qui décide de chaque ligne. `GET /api/mcp/servers` rend la même chose dans `grants`. Les noms des secrets sont affichés, jamais leur valeur.

![Réglages : les droits d'un serveur MCP](../../assets/screenshots/web/settings-mcp-grants.png)

## Ce que reçoit un serveur

| Capacité | Par défaut | Clé |
|---|---|---|
| Exister | aucun serveur | `mcp.enabled`, `mcp_servers.<nom>` |
| Lancer un programme | refusé pour `npx`, `uvx`… | `command`, [lanceurs](mcp-servers.md#3-installer-un-serveur-stdio) |
| Fichiers (stdio) | son propre dossier, `/var/lib/neo-mcp/servers/<nom>` | [`files`](mcp-servers.md#les-dossiers-dun-serveur) : dossiers à lire, dossiers à écrire |
| Les autres serveurs stdio | hors d'atteinte, [autant que le noyau le permet](mcp-servers.md#8-isolation-entre-serveurs) | `mcp.require_isolation: true` refuse un noyau plus faible |
| Réseau (stdio) | Internet, pas votre réseau privé | `network: false` le coupe entièrement |
| Secrets | aucun | `env`, `headers` : `${NOM}`, un par un |
| Poser une question à la personne | non | `elicitation` |
| Appeler le modèle | non | `sampling`, avec une carte à chaque fois |
| Temps, mémoire, taille des réponses | 120 s, 128 Mo, 50 Ko | `timeout_s`, `mcp.call_timeout_s`, `mcp.memory_max_mb` |

Un serveur déclaré par un **plugin** reçoit moins : toujours une carte par appel, pas d'OAuth, pas de question, pas de sampling, aucun dossier où écrire, et aucun outil dispensé de carte.

## Ce que reçoit un outil

La première règle qui s'applique décide :

1. `tools.exclude` : **éteint**, pour tout le monde.
2. `tools.include` n'est pas vide et ne le nomme pas : **éteint**.
3. `tools.ask` : une carte **à chaque appel**. « Toujours » n'est pas proposé, et ce qui avait été accordé avant ne compte plus.
4. `tools.allow` : **sans carte**.
5. sinon, la règle du serveur, `require_approval` : une carte (par défaut), ou aucune.

```yaml
mcp_servers:
  notes:
    command: /usr/local/bin/notes-mcp
    network: false            # rien à joindre, pas même la machine
    files:
      read: [/srv/docs]       # les dossiers du système et celui-ci, rien d'autre
    tools:
      exclude: [wipe]         # personne
      ask: [delete_note]      # une carte à chaque fois
      allow: [search]         # jamais de carte
```

Un outil à la fois dans `ask` et dans `allow` rend le serveur indisponible, avec la raison, jusqu'à ce que vous choisissiez. Un outil qui apparaît un jour dans le serveur suit la règle 5, et un outil **modifié** depuis son approbation est retenu jusqu'à ce que vous l'approuviez de nouveau.

## Qui le reçoit

Un outil atteint un agent quand tous les niveaux le laissent passer ; chacun ne peut que restreindre le précédent : le serveur et ses outils, puis `mcp.agent_tools.<agent>` (administrateur), puis `tools.mcp_tools` du profil de l'agent. Un agent qui déclare ses propres `mcp_servers` a ceux-là et seulement ceux-là, et personne d'autre ne les a. Les sous-agents ne reçoivent aucun outil MCP. Détails : [par outil et par agent](../config/mcp.md#outils-mcp--par-outil-et-par-agent).

## Retirer un droit

Cela vaut **dès l'appel suivant, même dans une conversation déjà ouverte** : neo rejuge les droits au moment de chaque appel, après la carte s'il y en a une : la réponse a pu prendre des minutes. L'agent apprend que l'outil ne lui est pas accordé ; le refus va au journal d'audit (`mcp.tool.call`, `denied`, avec la raison `server_off`, `server_gone`, `tool_off` ou `not_this_agent`), et chaque changement de droit y est aussi (`mcp.server.*`, `mcp.agent.tools`).

- Un appel **déjà en cours** se termine normalement ou à sa limite de temps ; son résultat revient. Le suivant est refusé. Pour l'arrêter tout de suite, arrêtez le tour.
- Un droit **ajouté** atteint les nouvelles conversations : une conversation ouverte garde sa liste d'outils.
- Une conversation, un agent ou une liste illisible ne donne aucun droit.

**Changer un secret** ne touche pas à la configuration : remplacez sa valeur dans l'interface (ou `PUT /api/env`), et le serveur reçoit la nouvelle à son prochain démarrage, tout de suite. Une valeur écrite dans `.env` l'emporte et se lit au démarrage de neo : changez-la là, puis redémarrez neo. Révoquez ensuite l'ancienne chez son éditeur.

## `network: false`

Le programme est lancé dans un espace de noms réseau vide. C'est pour les programmes déjà installés : un lanceur qui télécharge à chaque démarrage est refusé avec ce réglage. Le service doit avoir le droit de créer cet espace :

```bash
sudo systemctl edit neo-mcp      # ajoutez les deux lignes ci-dessous
```

```ini
[Service]
RestrictNamespaces=user net
```

Sans cela, le serveur n'est **pas lancé**, et dit pourquoi ; il ne tourne jamais avec le réseau à défaut. Le coût : les programmes de ce service peuvent alors créer leurs propres espaces de noms, ce qui expose davantage le noyau. Si ce n'est pas acceptable, laissez le service tel quel et n'utilisez pas `network: false`.

## Ce qui n'est pas couvert

- **Sur un vieux noyau**, les serveurs stdio sont moins séparés qu'annoncé ici : **Droits effectifs** le montre à la ligne *Isolation*, et [ce tableau](mcp-servers.md#8-isolation-entre-serveurs) dit ce qui manque. Sans isolation, ne mettez pas un serveur douteux à côté d'un serveur qui détient un jeton précieux.
- Le réseau ne s'accorde pas hôte par hôte : un serveur a Internet, ou rien.
- Un serveur distant fait ce qu'il veut de ce qu'on lui envoie. neo décide des appels qui partent, pas de ce qui s'y passe.

## Les serveurs que vous avez déjà

Rien ne change pour eux : `network` vaut `true`, `files`, `ask` et `allow` sont vides, `require_approval` garde sa valeur. Deux choses sont plus strictes : éteindre un outil ou un serveur vaut aussi pour les conversations ouvertes, et un serveur stdio n'écrit plus hors de son propre dossier, [`/tmp` compris](mcp-servers.md#après-la-mise-à-jour).

Pour resserrer sans rien casser : lisez **Droits effectifs**, passez en `ask` les outils qui écrivent ou suppriment, en `allow` ceux qui ne font que lire, remettez `require_approval: true` sur le serveur, puis essayez `network: false` sur les programmes qui n'en ont pas besoin, et **Tester**.
