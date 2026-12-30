# Combien de personnes un serveur peut servir

Un seul serveur neo répond à tout le monde : conversations, salons, tâches planifiées et sous-agents se le partagent. Cette page dit ce qui a été mesuré, comment les messages attendent, quels réglages changer et comment refaire les mesures. Elle ne donne pas de nombre de personnes par serveur : cela dépend surtout de **la vitesse de votre modèle**.

## Ce qui décide de l'attente

Un tour (un message et sa réponse) occupe une **place** jusqu'à la fin de la réponse, outils et accords compris. `tools.max_concurrent_turns` fixe le nombre de places : 2 par défaut, 64 au plus.

Quand les places sont prises, les messages attendent. L'attente se calcule par une division : avec 8 places et des réponses de 20 secondes, le serveur termine 24 réponses par minute, quel que soit son processeur. **neo est rarement la limite** : dans les mesures ci-dessous, il reste bien en dessous d'un cœur et de 150 Mio.

Pour un serveur que plusieurs personnes partagent, augmentez d'abord les places :

```yaml
tools:
  max_concurrent_turns: 16   # tours à la fois (1..64)
  max_waiting_turns: 100     # messages qui peuvent attendre une place (1..1000)
```

Vérifiez que votre fournisseur accepte autant d'appels à la fois, et suivez la mémoire : de longues conversations et de gros fichiers pèsent plus que les échanges courts de ces tests. Au-delà de 300 Mio, le serveur refuse de nouveaux tours tant que sa mémoire n'est pas redescendue.

## Qui passe d'abord

1. **Ce que quelqu'un attend** : un message, et les résultats des sous-agents qui reviennent dans une conversation. Dans l'ordre d'arrivée.
2. **Le reste** : tâches planifiées, Kanban, salons et appels de l'[API](api.md). Dans l'ordre d'arrivée, et seulement quand personne du premier groupe n'attend.

Un tour commencé n'est jamais arrêté pour en laisser passer un autre. Un serveur utilisé sans pause fait donc attendre ses tâches planifiées : donnez-lui plus de places.

## Quand il y a trop de messages

Rien ne grossit sans limite :

| Ce qui attend | Limite | Au-delà |
|---|---|---|
| Les messages qui attendent une place | `tools.max_waiting_turns` (100) | refusés aussitôt, avec une explication ; rien n'est écrit |
| Les tâches planifiées et les autres tours de fond | autant, comptés à part | l'exécution est marquée en échec et dit que le serveur est occupé |
| Le texte envoyé à une conversation qui répond déjà | 1 Mio par conversation | refusé, avec une explication |
| Les messages qui attendent dans un salon | `rooms.max_pending_per_room` | refusés |

Un message accepté n'est pas abandonné : si le serveur est plein ou manque de mémoire quand son tour vient, il attend.

## Mesures

Toutes les personnes écrivent au même moment, puis de nouveau dès que la réponse est là : bien plus que dans la réalité. Le modèle est simulé, avec environ un quart de seconde par réponse, pour mesurer neo lui-même. **Avec un vrai modèle, les réponses durent plus longtemps, et l'attente aussi.**

<!-- measures -->
<!-- /measures -->

## Limites connues

- **Dans une conversation, un accord occupe sa place** tant que personne n'y répond (5 minutes au plus par défaut, `approval_timeout_s`). Avec 2 places, deux cartes oubliées arrêtent tout le monde : une raison de plus d'augmenter les places. Les tâches planifiées et celles du Kanban rendent la leur pendant l'attente.
- **Les sous-agents** de tout le serveur font 2 appels au modèle à la fois par défaut (`delegation.llm_concurrency`, 16 au plus). C'est ce qui ralentit les sous-agents de nombreuses personnes, pas les places.
- **Les salons** ont aussi leur propre limite : `rooms.max_concurrent_turns` (3 par défaut, 8 au plus).
- **La base écrit une transaction à la fois**, avec SQLite comme avec PostgreSQL. Ce n'était pas la limite dans ces mesures.
- **Un seul serveur est actif à la fois**, même en [haute disponibilité](high-availability.md) : un second prend la relève, il ne partage pas la charge.

Non mesuré : de vrais modèles, de gros fichiers et de longues conversations, de vrais outils (leur coût est celui de ce qu'ils lancent), une base sur une autre machine.

## Refaire les mesures

Le test démarre le vrai serveur, avec un modèle et des outils simulés. Il n'appelle rien à l'extérieur et ne coûte rien.

```bash
cargo test --release -p neo-server --test load -- --ignored --nocapture
NEO_LOAD_ONLY=chat,tools NEO_LOAD_USERS=50 NEO_LOAD_SLOTS=16 cargo test --release -p neo-server --test load -- --ignored --nocapture
```

`NEO_LOAD_POSTGRES` ajoute les scénarios PostgreSQL : l'URL d'un serveur où le test peut créer une base, qu'il supprime à la fin. `NEO_LOAD_OUT` écrit les résultats dans un fichier, que `node scripts/load/compare.mjs <fichier>` compare à `scripts/load/baseline.json`.

GitHub le lance chaque nuit (`nightly.yml`), et l'exécution échoue quand une mesure est nettement moins bonne que la référence. Après un changement qui doit modifier les chiffres, téléchargez `load-results` depuis cette exécution et enregistrez-la comme nouvelle référence : `node scripts/load/compare.mjs results.jsonl --save`.
