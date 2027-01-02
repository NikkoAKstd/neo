# Slack et Teams

Parlez à vos agents là où votre équipe parle déjà : un message direct, ou une mention dans un canal. Un fil est une conversation de neo, que vous retrouvez aussi dans le navigateur. Quand une action demande votre accord, la carte s'affiche dans le fil, avec ses boutons.

Les deux sont fermés par défaut. Un administrateur relie neo à Slack ou à Teams une fois ; ensuite, chaque personne lie son compte.

> **Pas encore essayé sur un vrai espace de travail.** Les échanges avec Slack et Microsoft sont testés contre des [imitations strictes des leurs](contributing/connector-tests.md). Les deux fichiers d'application ci-dessous n'ont pas encore été importés ; celui de Teams suit le format publié par Microsoft.

## Lier votre compte

Un compte Slack ou Teams n'est pas un compte neo : tant qu'il n'est pas lié, neo lui dit seulement comment faire.

1. Dans neo, **Réglages → Intégrations → Slack et Teams**, choisissez **Lier un compte**. Un code s'affiche, valable 10 minutes et une seule fois.
2. Envoyez-le à neo en **message direct** : `lier ABCD-EFGH`.
3. Revenez dans neo : le compte qui a envoyé le code est affiché. Confirmez-le si c'est le vôtre.

![Réglages : un compte attend d'être confirmé](../assets/screenshots/web/chat-accounts.png)

Vous pouvez retirer le lien à tout moment, sur le même écran. C'est pris en compte au message ou au clic suivant.

## Parler à un agent

- **Message direct** : écrivez. Dans Slack, chaque message ouvre un fil et neo y répond ; continuez dans ce fil. Dans Teams, une discussion personnelle est une seule conversation.
- **Canal** : mentionnez neo (`@neo`). Il répond dans le fil. Il ne lit que les messages qui le mentionnent.
- La personne qui ouvre un fil est propriétaire de la conversation. Dans un canal, quelqu'un d'autre ouvre le sien.
- Plusieurs messages dans un même fil sont traités l'un après l'autre.

| Envoyez | Pour |
|---|---|
| `stop` | arrêter la réponse en préparation |
| `+1` ou `-1` | noter la dernière réponse du fil, bonne ou mauvaise ; après `-1`, vous pouvez dire ce qui n'allait pas. 👍 et 👎 marchent aussi. Avec `interface.ratings: false`, ce sont des messages ordinaires |
| 👍 / 👎 sous une réponse | la même note, par les boutons de Slack et de Teams, pour cette réponse-là. `-1` écrit permet toujours un commentaire |
| `nouveau` | en message direct, commencer une autre conversation dans le même fil |
| `lier CODE` | lier votre compte |

## Fichiers

**Vous envoyez.** Joignez un PDF, une image ou un autre fichier à votre message : l'agent le lit comme si vous l'aviez ajouté dans neo. Jusqu'à 6 fichiers par message, 10 Mio chacun, 25 Mio pour une image (PNG, JPEG, GIF, WebP). Ce qui ne peut pas être lu est nommé dans le fil, avec la raison, et le reste de votre message est traité.

**L'agent envoie.** Dans une conversation privée, ce que l'agent présente comme artefact (document, page, schéma, image…) arrive en fichier dans le fil. Dans Teams, vous l'acceptez d'abord : il va dans votre propre OneDrive. L'offre tient un jour, et jusqu'au redémarrage de neo.

- **Dans un canal, aucun fichier n'est jamais posté** : ses membres n'ont pas forcément vos droits. Les fichiers restent dans neo.
- Dans un canal de Teams, neo ne reçoit pas les fichiers : Microsoft ne les donne à une application que dans une conversation privée.
- neo ne télécharge que les fichiers d'un message qui lui est adressé, par un compte lié.
- Ce que dit un fichier est du texte venu de l'extérieur, comme une page web : les cartes d'approbation qui suivent disent que l'agent en a lu.

## Donner son accord

La carte montre l'action exacte. Deux boutons : **Approuver une fois** ou **Refuser**. « Toujours autoriser » n'existe pas ici : ce choix se fait dans neo.

- Un résultat qui ne peut pas être envoyé est signalé sur la tâche, avec la raison, jusqu'à son exécution suivante. Slack occupé ou injoignable est réessayé quelques fois avant. Seule une personne qui pourrait répondre à la carte dans neo peut y répondre, au moment du clic. Un clic ancien, ou venu d'ailleurs, ne fait rien.
- Dans un canal, les autres voient qu'une action attend, pas laquelle.
- Si la réponse est donnée dans neo, la carte est mise à jour dans le fil.
- Sans réponse après 15 minutes (`approval_timeout_s`), l'action est refusée.

Quand l'agent pose une question, répondez dans le fil, avec vos mots ou le numéro d'un choix.

## Relier Slack

C'est neo qui ouvre la connexion (le *Socket Mode* de Slack) : **rien n'a besoin d'être joignable depuis Internet**. Le serveur doit pouvoir joindre `slack.com` et `*.slack.com` en https.

Dans neo, **Réglages → Intégrations → Slack et Teams**, choisissez **Connecter** à côté de Slack (administrateur seulement) :

1. **Créer dans Slack** ouvre Slack avec l'application déjà remplie : choisissez l'espace de travail et validez.
2. Collez ses deux jetons. Le premier (`xapp-…`) se crée dans **Basic Information → App-Level Tokens**, avec le droit `connections:write`. Le second (`xoxb-…`) apparaît dans **Install App**, une fois l'application installée.
3. Choisissez l'agent des messages directs et, si vous voulez, des canaux.
4. **Vérifier et enregistrer** : neo demande à Slack si les jetons sont bons. S'il refuse, la raison s'affiche et rien n'est écrit. Sinon les jetons vont dans le coffre ; redémarrez avec le bouton proposé.

![Réglages : relier Slack, étape par étape](../assets/screenshots/web/chat-setup.png)

Le même écran dit ensuite si neo est connecté, ou pourquoi il ne l'est pas. Il faut un [coffre](config/mcp.md) pour y garder les jetons ; sans lui, mettez-les dans `.env`.

<details>
<summary>Sans l'interface</summary>

1. Sur [api.slack.com/apps](https://api.slack.com/apps) : **Create New App → From a manifest**, choisissez l'espace de travail et collez [`slack-app.yaml`](../examples/slack-app.yaml).
2. **Basic Information → App-Level Tokens** : créez un jeton avec le droit `connections:write`. Il commence par `xapp-`.
3. **Install App** : installez l'application dans l'espace de travail. Le jeton du bot commence par `xoxb-`.
4. Donnez les deux à neo, dans le coffre ou dans `.env` :

   ```
   SLACK_APP_TOKEN=xapp-…
   SLACK_BOT_TOKEN=xoxb-…
   ```

5. Dans `config.yaml`, puis redémarrez :

   ```yaml
   chat:
     public_url: "https://neo.exemple.fr"    # pour mettre des liens vers neo dans les messages
     language: fr                            # ce que neo écrit lui-même : en ou fr
     slack:
       enabled: true
       agent: default                        # qui répond aux messages directs
   ```

</details>

Le journal du serveur dit `slack: connected`, ou pourquoi la connexion échoue.

**Une application reliée avant les fichiers** continue de marcher. Quand quelqu'un envoie un fichier, neo dit quel droit manque. Pour les donner : sur api.slack.com, *OAuth & Permissions → Bot Token Scopes*, ajoutez `files:read` (lire les fichiers envoyés) et `files:write` (envoyer ceux de l'agent), puis **Reinstall to Workspace**. Rien à changer dans neo si le jeton reste le même.

## Relier Teams

C'est Microsoft qui appelle neo : **une adresse doit être joignable depuis Internet**, en https : `https://<votre adresse>/api/chat/teams`.

Dans neo, **Réglages → Intégrations → Slack et Teams**, choisissez **Connecter** à côté de Teams (administrateur seulement) :

1. Vérifiez l'adresse de neo : c'est celle que Microsoft appellera.
2. Dans le [Developer Portal de Teams](https://dev.teams.microsoft.com), ou avec une ressource *Azure Bot*, enregistrez un bot **single tenant**. Donnez-lui l'adresse affichée comme *messaging endpoint*, activez le canal Teams et créez un secret client. Recopiez dans neo l'identifiant d'application, celui de l'annuaire et la **valeur** du secret.
3. **Télécharger l'application** donne un zip déjà rempli : ajoutez-le dans le centre d'administration de Teams (*Applications Teams → Gérer les applications → Charger*).
4. Choisissez qui répond, puis **Vérifier et enregistrer** : neo demande à Microsoft si les identifiants et le secret sont bons. Redémarrez avec le bouton proposé.

neo ne peut pas vérifier lui-même que Microsoft joint son adresse : l'écran dit quand il a reçu un message de Teams pour la dernière fois.

<details>
<summary>Sans l'interface</summary>

1. Dans le [Developer Portal de Teams](https://dev.teams.microsoft.com), ou avec une ressource *Azure Bot*, enregistrez un bot **single tenant**. Notez l'identifiant d'application et celui de l'annuaire (tenant), et créez un secret client.
2. Donnez-lui l'adresse ci-dessus comme *messaging endpoint*, et activez le canal Teams.
3. Copiez le dossier [`examples/teams`](../examples/teams/manifest.json) : dans `manifest.json`, remplacez les deux `00000000-…` par l'identifiant d'application, et `neo.example.com` par votre adresse. Mettez les trois fichiers dans un zip, sans dossier, et ajoutez l'application dans le centre d'administration de Teams (*Applications Teams → Gérer les applications → Charger*).
4. Donnez le secret à neo, dans le coffre ou dans `.env` : `TEAMS_APP_SECRET=…` (sur Kubernetes, [l'identité du pod](installation/kubernetes-identity.md) peut le remplacer)
5. Dans `config.yaml`, puis redémarrez :

   ```yaml
   chat:
     public_url: "https://neo.exemple.fr"
     teams:
       enabled: true
       app_id: "11111111-2222-3333-4444-555555555555"
       tenant_id: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
       agent: default
   ```

</details>

Chaque appel doit porter un jeton signé par Microsoft pour votre application, et venir de votre annuaire. Tout le reste est refusé.

**Une application ajoutée avant les fichiers** : téléchargez-la de nouveau depuis neo et mettez-la à jour dans Teams. Ou, à la main, dans son `manifest.json`, mettez `supportsFiles` à `true`, augmentez `version`, et envoyez-la de nouveau. D'ici là, Teams ne propose pas de joindre un fichier.

**Rendre l'adresse joignable.** Le serveur doit joindre `login.botframework.com`, `login.microsoftonline.com` l'adresse d'où Teams répond (`smba.trafficmanager.net`), et `*.sharepoint.com` pour les fichiers. N'ouvrez que ce chemin, comme pour les [webhooks](webhooks.md#rendre-ladresse-joignable). Derrière un SSO :

```
OAUTH2_PROXY_SKIP_AUTH_ROUTES=POST=^/api/chat/teams$
```

## Ouvrir un canal

Un canal est lu par tous ses membres, qui n'ont pas forcément les droits de la personne qui demande. Il reste donc fermé tant qu'un administrateur ne l'a pas mis dans la liste, avec l'agent qui y répond : dans **Réglages → Intégrations → Slack et Teams → Modifier**, collez le lien du canal ou son identifiant. Dans `config.yaml` :

```yaml
chat:
  slack:
    channels:
      - {id: C0123456789, agent: support}
  teams:
    channels:
      - {id: "19:…@thread.tacv2", agent: support}
```

L'identifiant, pas le nom : dans Slack, en bas des détails du canal ; dans Teams, dans le lien du canal. Invitez ensuite neo dans le canal (Slack : `/invite @neo` ; Teams : ajoutez l'application à l'équipe).

Dans un canal, l'agent n'écrit pas sa mémoire et ne cherche pas dans vos autres conversations. Il lit toujours sa propre mémoire et ses documents : choisissez un agent fait pour cela.

## Résultats des tâches planifiées

Dans le formulaire d'une tâche planifiée, **Où envoyer le résultat** propose :

- **Slack : message privé**, aux comptes liés du propriétaire de la tâche ;
- **Slack : canal …**, l'un des [canaux ouverts](#ouvrir-un-canal). Tous ses membres lisent le résultat. Impossible pour une tâche dont seul le propriétaire lit les résultats. La liste montre le nom du canal ; une application connectée avant cela a besoin des droits `channels:read` et `groups:read` (*OAuth & Permissions → Bot Token Scopes*, puis **Reinstall to Workspace**), sinon son identifiant est affiché.

Le message contient le résultat et un lien vers la conversation de l'exécution (réglez `chat.public_url`). Un échec est signalé ; dans un canal, sans en dire la cause. Une réponse `[SILENT]` n'envoie rien. L'accès, le lien et la liste des canaux sont revérifiés à chaque envoi. Seule une personne choisit cette destination, dans l'interface web : un agent ne peut ni la fixer, ni changer la consigne d'une telle tâche.

Pas encore : Teams, répondre dans le fil pour poursuivre la conversation de l'exécution, et une limite du nombre de messages. Un canal où neo n'a pas été invité est refusé au moment de le choisir, et l'écran le dit.

## Ce qui ne change pas

- Un message est une demande de la personne qui l'envoie : mêmes droits, mêmes budgets, même journal d'audit. Désactiver un compte dans neo le coupe ici aussi, même pendant une réponse.
- **neo ne répond que dans le fil qui a demandé.** L'agent ne choisit ni le canal ni la personne, et n'a aucun outil pour écrire ailleurs.
- D'ici, un agent ne crée pas de tâche planifiée, ne lance pas de sous-agent qui continue après la réponse et ne change aucun réglage de neo.
- Ce que vous écrivez passe par Slack ou Microsoft et y reste : ce sont leurs règles de conservation qui s'y appliquent, pas celles de neo.
- Si neo redémarre pendant une réponse, le fil est prévenu : renvoyez le message.

Tous les réglages : [`chat`](config/automation.md#chat--slack-et-teams).
