# Vos commandes et vos agents

Une consigne répétée devient une commande, un rôle devient un agent : un fichier Markdown chacun. [La CLI](../cli.md).

## Commandes personnalisées

Une consigne que vous répétez devient une commande : un fichier Markdown par commande, dont le nom est celui du fichier.

```markdown
---
description: Rédiger les notes d'une version
argument-hint: <version>
---
Rédige les notes de la version $1 à partir des commits depuis la version précédente.
```

Enregistré dans `commands/notes-version.md`, il s'appelle par `/notes-version 1.3.0` : dans la CLI (REPL et `neo -p`), le chat web, l'app et les éditeurs. L'en-tête est facultatif.

- **Où** : `~/.neo/commands/` (`$NEO_HOME/commands/`) pour toutes vos conversations ; `.neo/commands/` à la racine d'un dépôt pour ce projet seulement, dans la CLI et les éditeurs (à partager dans Git avec l'équipe). Celle du projet l'emporte, puis la vôtre, puis le skill du même nom.
- **Arguments** : `$ARGUMENTS` reçoit tout ce qui suit le nom, `$1` à `$9` ses mots (des guillemets en groupent plusieurs). Sans emplacement dans le texte, les arguments sont ajoutés à la fin.
- **Nom** : 1 à 40 lettres minuscules, chiffres et tirets, en commençant par une lettre ; pas celui d'une commande de neo (`help`, `new`, `model`…).
- Le fichier est relu à chaque appel, 64 Kio au plus, liens symboliques ignorés. C'est du texte pour le modèle : rien n'y est exécuté, et l'agent garde ses droits et ses demandes d'accord habituels. Lisez les commandes d'un dépôt que vous ne connaissez pas avant de les appeler.
- Sur le web : Réglages → Skills → Commandes personnalisées (écriture réservée aux administrateurs). La sauvegarde Git les inclut.

Une commande `/nom-de-skill [instruction]` d'un skill activé envoie le contenu du skill au modèle, comme dans l'app.

## Agents personnalisés

Un fichier `<dossier de données>/agents/<nom>.md` définit un **sous-agent préréglé** que `delegate_task` peut nommer (`{"tasks":[{"goal":"…","agent":"reviewer"}]}`) ; le serveur et la CLI les lisent à chaque délégation (pas de redémarrage) et le modèle voit leur liste dans la description de l'outil.

```markdown
---
description: Relit un diff sans rien modifier
tools: [file, web]        # read (fichiers, sans écriture), file, terminal, web, search ; défaut : tous
max_rounds: 12            # tours d'outils au plus (1 à tools.max_rounds) ; défaut : le réglage global
model: rapide             # un modèle déclaré dans config.yaml (ou `auto` : routage par difficulté, voir config.md) ; défaut : celui des sous-agents
---
Tu es un relecteur exigeant. Cherche les bogues, pas le style. …
```

Le corps est le rôle, ajouté au prompt du sous-agent. Un agent ne peut que **retirer** des outils (jamais en ajouter ; les `toolsets` de la tâche réduisent encore) ; approbations, plancher dur et politique du profil s'appliquent comme à tout sous-agent.

Le nom (`[a-z0-9_-]`, 40 caractères au plus) est celui du fichier sauf clé `name`. Limites : 32 agents, 16 Ko par fichier. `neo agents` liste ce qui est lu et pourquoi un fichier est ignoré ; `neo agents new <nom>` écrit un modèle à compléter.

Un agent peut aussi être **propre à un profil** : `<dossier de données>/profiles/<profil>/agents/<nom>.md` remplace l'agent global du même nom pour ce profil. Le modèle les découvre avec `delegate_task {"action":"agents"}`.

Le nom `explore` est celui de l'agent intégré qui [répond aux questions sur les fichiers](../config/agents.md#delegation--sous-agents) (outils `read`, 25 tours) : un fichier `explore.md` le remplace, par exemple pour lui donner un `model:` moins cher.
