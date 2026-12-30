# Mode Matrix et sous-agents

Quand l'agent répartit le travail, et comment suivre ce qu'il confie. [Toutes les pages sur l'interface](../web.md).

## Mode Matrix

Juste sous l'effort, l'interrupteur *Mode Matrix* laisse l'agent **décomposer le travail** :

1. il cherche la liste des éléments (fichiers, pages, questions) ;
2. il lance un sous-agent par élément ;
3. il fait vérifier les trouvailles par d'autres ;
4. il ne ramène dans la conversation que la synthèse.

C'est utile quand la même étape vaut pour beaucoup d'éléments (auditer, migrer, comparer, relire). Pour une petite tâche, l'agent travaille seul comme d'habitude.

![Chat : le mode Matrix, sous l'effort](../../assets/screenshots/web/chat-matrix.png)

- **Pour un seul message**, écrivez « mode Matrix » dedans (« relis tous les tests en mode Matrix ») ; `/matrix [on|off]` fait la même chose que l'interrupteur. Il faut les outils (`tools.enabled`), ou le dossier ouvert dans [un éditeur](../editors.md#où-lagent-travaille), ou [`neo --tools local`](../cli.md#outils-sur-votre-machine---tools-local) dans le terminal.
- **Le coût** : chaque agent est facturé comme une conversation. `routing.delegation` leur donne un modèle moins cher, et une carte demande votre accord au-delà de 25 agents ([réglages](../config/agents.md#delegation--sous-agents)).
- **La durée** : un agent qui travaille plus de 10 minutes est arrêté. Augmentez **Durée maximale d'un sous-agent** (Réglages › Configuration › Outils et exécution, `delegation.child_timeout_s`, 4 heures au plus, puis redémarrage).

**Pendant le travail**, un panneau au-dessus du message montre une ligne par phase et **un signe par agent** : il change tant que l'agent travaille, se fige une fois l'agent terminé, devient une croix s'il a échoué. Vous pouvez continuer la conversation ; le rapport arrive de lui-même.

![Chat : une dispersion en cours](../../assets/screenshots/web/chat-matrix-run.png)

- *Suspendre* laisse finir les agents au travail sans en lancer d'autres.
- *Arrêter* s'arrête là et rapporte ce qui est fait.
- *Voir les agents* donne le détail et permet d'en arrêter un seul : la raison sous un agent qui n'a pas abouti (l'erreur du fournisseur de modèle, par exemple), et pour chacun un *Journal* de ses appels d'outils et de ses erreurs. Les journaux sont gardés en mémoire, pour les derniers agents seulement.

**Si le serveur redémarre** (mise à jour, plantage), la dispersion continue d'elle-même : les résultats déjà là sont gardés et les agents coupés repartent de leur propre historique. Un agent qui attendait votre accord le redemande. Elle revient **en pause**, en disant pourquoi, dans trois cas ; *Reprendre* la relance :

- le serveur est resté arrêté plus d'un jour ;
- il a redémarré plusieurs fois sans qu'aucun agent n'aboutisse ;
- le compte à qui elle appartient a été fermé.

## Suivre un sous-agent

Hors du mode Matrix aussi, l'agent peut confier une partie du travail à des sous-agents, qui avancent en arrière-plan. Pendant qu'ils travaillent, une ligne au-dessus du message dit combien ils sont, et **Suivre** ouvre un volet à droite. Le bouton *Sous-agents*, en haut de la conversation, rouvre ce volet plus tard : il liste les sous-agents de la conversation, au travail ou terminés.

Ouvrez-en un pour voir ce qu'il fait : chaque outil appelé, avec ses **arguments** et sa **sortie**, ce qu'il a écrit en route, puis son compte rendu. Le volet se remplit pendant qu'il travaille. *Arrêter* ne met fin qu'à ce sous-agent ; l'agent en est averti.

![Chat : suivre un sous-agent, ses outils, leurs arguments et leur sortie](../../assets/screenshots/web/chat-subagents.png)

Le détail est gardé pour les 50 sous-agents les plus récents du serveur, et part avec la conversation. Au-delà, le volet montre encore le compte rendu. Une sortie très longue est coupée dans le volet. Les sous-agents du mode Matrix ont leur propre panneau, ceux d'un [graphe](../workflows.md) leur carte.
