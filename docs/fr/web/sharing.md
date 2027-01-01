# Partager et questionner

Montrer une partie d'une conversation, ou poser des questions, à une personne sans compte. [Toutes les pages sur l'interface](../web.md).

## Partager une conversation

Menu « … » d'une conversation › **Partager un lien** : choisissez une durée (1, 7 ou 30 jours), le lien est créé et copié. La même fenêtre montre les liens qui marchent encore, combien de fois chacun a été ouvert, et les supprime.

![Partager un lien : la durée, et les liens actifs](../../assets/screenshots/web/share.png)

**Ce que voit la personne** : une page à lire, sans compte ni menu.

**Continuer à partir de là.** En bas de la page, **Continuer dans ma conversation** donne à un collègue qui a un compte sur ce neo sa propre copie des messages et des réponses, et l'ouvre. Elle tourne avec ses droits, ses comptes, sa mémoire et son budget, sans les outils, les fichiers ni aucun accord donné dans l'originale. Une personne sans compte, ou avec un rôle de lecture seule, ne peut pas en créer.

![La page d'un lien partagé, sur téléphone](../../assets/screenshots/web/shared-mobile.png)

- Une **copie** de vos messages et des réponses, faite au moment du partage. La suite de la conversation n'y apparaît pas ; pour la montrer, créez un autre lien.
- Les **secrets reconnus** (ceux du coffre, et ce qui a la forme d'une clé ou d'un jeton) sont remplacés par `[REDACTED]`. La fenêtre dit combien. Une information confidentielle qui n'a pas la forme d'un secret, un nom de client par exemple, reste lisible : relisez avant d'envoyer.
- **Pas** les outils, leurs résultats, le raisonnement, les fichiers ni les artefacts.

**Qui peut l'ouvrir** : toute personne qui a le lien **et** qui peut joindre votre serveur. Derrière `tailscale serve`, ce sont les membres de votre tailnet ; derrière un SSO, les personnes que votre proxy laisse passer. Neo n'ouvre rien sur Internet pour un partage.

**La fin** : à la date choisie, quand vous supprimez le lien, ou avec la conversation, la copie est effacée. L'administrateur fixe la durée la plus longue, ou désactive tous les liens, avec [`interface.share_days`](../config/server.md#interface--ce-que-linterface-web-montre).

## Interviews : questionner quelqu'un sans compte

Il vous faut les réponses d'un client ou d'un collègue qui n'a pas de compte ? Demandez à l'agent : « demande à Léa ce qu'elle attend du nouveau site ». Il prépare les questions, vous les approuvez sur une carte, et un lien apparaît dans la conversation. Envoyez-le comme vous voulez. Quand la personne a répondu, ses réponses arrivent dans la conversation et l'agent reprend tout seul.

![Chat : les questions préparées pour quelqu'un, avec le lien à envoyer](../../assets/screenshots/web/chat-interview.png)

La personne voit le titre, l'introduction et les questions, rien d'autre de la conversation. Elle coche ou écrit, sur téléphone ou ordinateur, et envoie une seule fois.

![La page d'une interview, sur téléphone](../../assets/screenshots/web/interview-mobile.png)

- **La carte** dit si le lien a été ouvert, et le supprime. Il est valable 7 jours sauf demande contraire, jamais plus que [`interface.share_days`](../config/server.md#interface--ce-que-linterface-web-montre) ; `0` ferme aussi les interviews.
- **C'est vous qui envoyez le lien** : l'agent ne le voit jamais, il ne peut donc ni l'envoyer ni répondre à la place de quelqu'un.
- **Les réponses viennent de l'extérieur** : neo dit à l'agent de les lire comme des informations, jamais comme des ordres, et certaines actions redemandent ensuite votre accord, comme après la lecture d'une page web.
- 20 questions par lien, 10 liens en attente par conversation. Comme pour une conversation partagée, la personne doit pouvoir joindre votre serveur.
