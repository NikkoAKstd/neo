# Tests avec Slack, Teams et les programmes de l'API

neo parle à des services qu'il ne maîtrise pas. Leurs tests sont de trois sortes, jamais mélangées dans les résultats :

| Couverture | Face à quoi | Quand |
|---|---|---|
| **Simulé** (*mocked*) | des imitations simples, dans les tests de neo | à chaque pull request |
| **Contrat** (*contract*) | des doublures strictes, qui refusent ce que le vrai service refuse ; pour l'API, les vrais programmes des autres | à chaque pull request |
| **Réel** (*live*) | le vrai service, avec des comptes faits pour les tests | chaque mercredi et à la main, si les comptes sont réglés |

Un essai réel au vert dit que cela marchait ce jour-là. Il ne promet pas que le service ne tombera pas ou ne changera pas demain.

> **La partie réelle n'a pas encore tourné** : aucun compte de test n'est réglé. Les doublures suivent les formats publiés et les bibliothèques officielles de Slack et de Microsoft.

## Les lancer

```bash
node scripts/connectors.mjs                      # simulé et contrat, pour les trois fournisseurs
node scripts/connectors.mjs slack --contract     # un fournisseur, une couverture
node scripts/connectors.mjs slack --live         # le vrai Slack
```

Les programmes qui appellent l'API sont à [installer d'abord](../../../scripts/openai-clients/README.md). Le tableau final a une ligne par fournisseur et une colonne par couverture. Ce qui n'a pas tourné est noté *not run*, jamais réussi.

Sur GitHub, *Actions › Connectors › Run workflow* fait les trois couvertures et montre le même tableau.

## Ce qui est essayé

| | Slack | Teams | Programmes (`/v1`) |
|---|---|---|---|
| Connexion | identification, Socket Mode, connexion coupée | identification, clés de signature de Microsoft, clé falsifiée refusée | adresse, clé, modèle |
| Parcours complet | message, réponse, fichier reçu et envoyé, approbation, refus, approbation dans un canal | message, réponse dans un fil, approbation, refus ; imitation seulement : fichier reçu et accepté | réponse entière et en flux, action approuvée dans neo |
| Événements | répétés, en retard, dans le désordre | répétés | |
| Pannes | limite de débit, `503`, réponse perdue, droit retiré | limite de débit, `503`, réponse perdue, application retirée | tour échoué, limite de débit |
| Identifiants | mauvais puis bon jeton, jeton révoqué | mauvais puis bon secret, jeton expiré | clé inconnue ; en réel : mauvaise clé du fournisseur de modèles |

Les programmes sont les bibliothèques officielles d'OpenAI pour Python et JavaScript, l'AI SDK de Vercel, et `llm`.

**Ce qui reste simulé, même en réel.** Ni Slack ni Microsoft ne laissent un programme écrire ou appuyer sur un bouton à la place d'une personne. Un relais placé entre neo et le service le fait, sur un message qui y est vraiment ; c'est lui aussi qui provoque les pannes. Les résultats nomment ces scénarios. Tout ce que neo envoie est réel. Pour Teams, cela veut dire que l'appel de Microsoft vers un neo public n'est **pas** essayé : à vérifier une fois à la main, avec un vrai message, puis un fichier dans une conversation privée : un programme n'a pas de OneDrive. Pour Slack, [vous pouvez jouer la personne](#jouer-la-personne).

## Préparer les comptes

N'utilisez jamais un espace où des gens travaillent, ni un espace personnel. Les tests écrivent, approuvent et effacent. Ils s'arrêtent avant le premier message si le nom de l'espace ou de l'équipe ne contient pas le mot `test`.

Ne collez jamais un jeton dans une issue, une pull request ou une conversation. Si cela arrive, révoquez-le.

### Slack

1. Créez un nouvel espace de travail dont le nom contient le mot `test`, par exemple `neo test`.
2. Sur [api.slack.com/apps](https://api.slack.com/apps), créez une application **From a manifest** dans cet espace, avec [`slack-app.yaml`](../../examples/slack-app.yaml). Elle demande les sept droits que neo utilise, et aucun autre. Gardez-la pour les tests : Slack partage les événements entre tous les programmes connectés à une même application.
3. Dans *Basic Information › App-Level Tokens*, créez un jeton avec le seul droit `connections:write`.
4. Dans *Install App*, installez-la et copiez le jeton du bot.
5. Créez un canal pour les tests et invitez l'application : `/invite @neo`.

| Nom | Valeur | Sorte |
|---|---|---|
| `NEO_LIVE_SLACK_TEAM` | identifiant de l'espace, `T…` | variable |
| `NEO_LIVE_SLACK_PERSON` | votre identifiant de membre dans cet espace, `U…` (*Profil › Copier l'identifiant de membre*) | variable |
| `NEO_LIVE_SLACK_CHANNEL` | identifiant du canal de test, `C…` | variable |
| `NEO_LIVE_SLACK_APP_TOKEN` | le jeton `xapp-…` | **secret** |
| `NEO_LIVE_SLACK_BOT_TOKEN` | le jeton `xoxb-…` | **secret** |

### Teams

Un compte Teams gratuit ou personnel ne suffit pas : Microsoft demande un [compte professionnel ou scolaire](https://learn.microsoft.com/en-us/microsoftteams/platform/toolkit/accounts) pour créer une application. Utilisez une organisation Microsoft 365 réservée aux tests. Sans elle, laissez Teams de côté : sa partie réelle est sautée.

1. Créez une équipe dont le nom contient le mot `test`, avec un canal pour les tests.
2. Enregistrez un bot à locataire unique et ajoutez son application à cette seule équipe : étapes 1 et 3 de [Relier Teams](../chat.md#relier-teams). Les tests ne demandent aucune adresse publique.

| Nom | Valeur | Sorte |
|---|---|---|
| `NEO_LIVE_TEAMS_APP_ID` | identifiant d'application du bot | variable |
| `NEO_LIVE_TEAMS_TENANT` | identifiant de l'organisation (locataire) | variable |
| `NEO_LIVE_TEAMS_TEAM` | identifiant de l'équipe, `19:…@thread.tacv2` (décodé depuis *Obtenir le lien vers l'équipe*) | variable |
| `NEO_LIVE_TEAMS_CHANNEL` | identifiant du canal, `19:…@thread.tacv2` (décodé depuis *Obtenir le lien vers le canal*) | variable |
| `NEO_LIVE_TEAMS_PERSON` | identifiant d'objet, dans Microsoft Entra, d'un membre de l'équipe | variable |
| `NEO_LIVE_TEAMS_SECRET` | secret client de l'application, de courte durée | **secret** |

### Un vrai modèle, pour l'API

| Nom | Valeur | Sorte |
|---|---|---|
| `NEO_LIVE_MODEL_URL` | adresse d'un fournisseur compatible OpenAI | variable |
| `NEO_LIVE_MODEL_NAME` | un modèle qui sait utiliser des outils | variable |
| `NEO_LIVE_MODEL_KEY` | une clé réservée aux tests, avec un plafond de dépense bas | **secret** |

Un essai fait une vingtaine d'appels courts.

### Où les mettre

- **Sur GitHub** : *Settings › Environments*, créez `connectors-live`, n'y autorisez que les branches `develop` et `main`, puis ajoutez les variables et les secrets ci-dessus. Les pull requests ne les reçoivent jamais.
- **Sur votre poste** : dans un fichier hors du dépôt, lisible par vous seul, chargé le temps d'un essai :

  ```bash
  (set -a; . ~/neo-live.env; node scripts/connectors.mjs slack --live)
  ```

Une valeur qui manque fait sauter le fournisseur, et le tableau la nomme.

## Jouer la personne

Avec `NEO_LIVE_SLACK_BY_HAND=1`, le terminal vous dit quoi écrire et sur quoi appuyer dans Slack : un message, une approbation, puis une approbation dans le canal. Vous avez trois minutes à chaque fois. Les autres scénarios restent simulés.

```bash
(set -a; . ~/neo-live.env; NEO_LIVE_SLACK_BY_HAND=1 node scripts/connectors.mjs slack --live)
```

## Révoquer le jeton

Le scénario *token revoked* révoque pour de bon le jeton du bot Slack : en réel, il ne tourne que si vous le demandez, avec `NEO_LIVE_SLACK_REVOKE=1` ou la case du workflow. Réinstallez ensuite l'application, et mettez le nouveau jeton à la place de l'ancien.

## Lire un échec

Un échec donne le fournisseur, le scénario, l'étape attendue et les derniers appels : méthode, statut, nom de l'erreur, identifiant de la requête chez Slack ou Microsoft. C'est cet identifiant que leur assistance demande. Aucun jeton ni texte de message n'est écrit, et un essai dont la sortie contient un secret échoue, le secret masqué.

## Ce qui reste après

Le dernier scénario efface tous les messages envoyés par neo. Ce qu'une personne a écrit à la main reste : neo n'a pas le droit de l'effacer. Si un essai est arrêté avant la fin, supprimez les messages de neo dans le canal de test et dans sa conversation privée.
