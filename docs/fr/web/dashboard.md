# Dashboard

Ce qui se passe, et ce que cela coûte. [Toutes les pages sur l'interface](../web.md).

![Dashboard : tableau de bord en widgets](../../assets/screenshots/web/today.png)

![Dashboard, thème clair](../../assets/screenshots/web/today-light.png)

**Personnaliser** ajoute, retire et ordonne les widgets (glisser ou flèches), sur une ou deux colonnes : Maintenant, Plan en cours, À venir (cron), Tâches (Kanban), Métriques, Dépenses, Reprendre, Serveur, **Journal**. Chacun a ses filtres : période, mesure, vue et modèles pour les Métriques ; période et vue jour / modèle / agent pour les Dépenses ; colonnes et tableau pour les Tâches…

La disposition est enregistrée sur le serveur, donc retrouvée d'un navigateur à l'autre (réglages de l'agent par défaut, clé `webui.today_layout` ; le navigateur en garde une copie, `neo.today.layout`, pour l'affichage immédiat et hors ligne). Les widgets se relisent chaque minute ; une tâche bloquée s'ouvre d'un clic (`/kanban/?id=<tâche>&board=<tableau>`).

**Pastilles.** Sur **Dashboard**, le nombre d'entrées du journal pas encore marquées comme lues ; sur **Chat**, le nombre de demandes qui attendent votre réponse (un point pulsé indique seulement qu'un tour est en cours). L'infobulle dit ce que chacune compte. En bas du menu, « à voir » ou « en échec » n'apparaît que si le diagnostic du serveur signale quelque chose ; un clic ouvre le détail.

**Journal.** Les derniers événements du serveur : fins de tâches planifiées, Kanban terminé ou bloqué, tours en échec, sous-agents (les 1000 plus récents, sans contenu de conversation ; `GET /api/feed`). Chaque ligne porte ses actions :

- **Relancer** une tâche planifiée en échec, **Ouvrir** la conversation d'un tour en échec, **Voir le tableau** pour le Kanban, **Ouvrir le lien** d'une ligne libre ;
- **Demander à l'agent** : une nouvelle conversation s'ouvre avec un brouillon qui cite l'événement ; rien n'est envoyé avant votre validation.

Un script peut ajouter sa **ligne libre** : `neo feed post "Déploiement fini" --status ok --link https://…`, ou `POST /api/feed {"title","status"?,"link"?}` (événement `custom`, lien http(s) seulement, texte traité comme une donnée). Si le widget n'est pas affiché, un bandeau en haut du Dashboard le dit et propose « Afficher le journal » ou « Tout marquer comme lu ».

![Dashboard : widget Journal](../../assets/screenshots/web/today-journal.png)

**Dépenses.** Le registre quotidien (agent principal et sous-agents) en dollars : la dépense du jour face à `budget.daily_usd`, puis la période par jour, par modèle ou par agent. Le coût réellement facturé, quand le fournisseur le rapporte (OpenRouter), remplace l'estimation ; un modèle sans prix est listé comme « non compté ».

![Dashboard : widget Dépenses](../../assets/screenshots/web/today-spending.png)

<details>
<summary>En détail : comment la dépense est calculée</summary>

- L'estimation prend les `price_input` / `price_output` des modèles, à défaut le prix indicatif de la table intégrée. Les jours antérieurs à l'enregistrement du coût facturé gardent l'estimation, et le registre ne remonte pas avant son introduction.
- `image_generate`, `video_generate` et `text_to_speech` y entrent sous le nom de leur modèle : image et vidéo au montant que le fournisseur rapporte (`usage.cost`), synthèse vocale au nombre de caractères envoyés multiplié par le `price_input` du modèle (dollars par million).
- Les graphiques par jour montrent toute la période, jours sans activité compris (une barre par semaine au-delà de 92 jours).
- API : `GET /api/analytics/cost?days=&profile=`.

</details>

## Le bureau

En haut du Dashboard (ou Ctrl K, « bureau »), vos agents en pixel art, en direct. C'est l'intérieur d'un vaisseau : chaque agent a son siège, et un câble pour se brancher.

![Le bureau : les agents dans leur siège à bord du vaisseau, avec ce que chacun fait maintenant](../../assets/screenshots/web/office.png)

- **Branché**, les yeux fermés, le code défile sur son écran : il travaille. L'étiquette dit ce qu'il fait (« lance une commande », « cherche sur le web ») et ses sous-agents sont autour du siège.
- **Il lève la main**, écran et lampes orange : il attend votre accord ou votre réponse.
- **Débranché**, réveillé, sa tasse à portée : il est libre. Cliquez pour lui confier un travail.

Sous chaque siège, les conversations sur lesquelles il travaille ; un clic en ouvre une. Vous ne voyez que les conversations que vous pouvez ouvrir. Les animations s'arrêtent si votre système demande moins de mouvement.

## Bilan du mois

Réglages → Usage : ce que le mois a coûté, comparé au mois d'avant (aux mêmes jours si le mois n'est pas fini), par modèle, avec les conversations les plus chères.

Il dit aussi **où un modèle moins cher aurait pu suffire** : il regarde les conversations courtes et sans outil, et recalcule leur coût avec le modèle que vous avez choisi pour les demandes simples (`routing.auto.simple`), sinon le moins cher de vos modèles déclarés. C'est une piste, pas un verdict : « Relire les plus chères » ouvre ces conversations, et [`neo eval -m`](../cli/eval.md#comparer-des-modèles-sur-vos-cas) compare les deux modèles sur vos cas.

Au début de chaque mois, une ligne du **Journal** mène au bilan du mois passé. Tout est calculé sur place, d'après le registre local et vos prix ; les mois se comptent en UTC. API : `GET /api/analytics/month?month=AAAA-MM`.

![Réglages : bilan du mois](../../assets/screenshots/web/settings-month.png)

![Réglages : bilan du mois, sur téléphone](../../assets/screenshots/web/settings-month-mobile.png)

## Budgets des providers

Réglages → Usage : pour chaque provider, le **solde restant** quand une clé d'API permet de le lire, et ce que neo y a **dépensé** aujourd'hui et sur 30 jours, avec le plafond du jour `budget.daily_usd` en tête.

| Fournisseur | Solde |
|---|---|
| OpenRouter | `/credits` (crédits du compte) et `/key` (limite de la clé) |
| DeepSeek | `/user/balance`, une ligne par monnaie |
| Moonshot | `/users/me/balance` |
| OpenAI, Anthropic, Groq et les autres | pas de solde par clé : la ligne le dit et ne montre que la dépense locale |
| harnais externe, Vertex | pas de solde |

![Réglages : budgets des providers](../../assets/screenshots/web/settings-provider-budgets.png)

![Réglages sur téléphone : budgets des providers](../../assets/screenshots/web/settings-provider-budgets-mobile.png)

- Les soldes sont lus à l'ouverture de l'onglet et par « Actualiser », jamais en continu. Un solde illisible (clé refusée, fournisseur injoignable) s'affiche en erreur sur sa ligne sans gêner les autres.
- L'hôte de `base_url` décide du fournisseur : une adresse qui ne fait que contenir son nom n'envoie jamais la clé.
- Les providers qui ont la même adresse et la même clé sont un seul compte : une seule ligne, leurs dépenses additionnées, les autres noms rappelés sous « Même compte que » (cas de `default`, tiré de `llm:`).
- API : `GET /api/provider/balance` (session authentifiée ; aucune clé dans la réponse).
