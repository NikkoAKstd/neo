# Combien de personnes un serveur peut servir

Un seul serveur neo répond à tout le monde : conversations, salons, tâches planifiées et sous-agents se le partagent. Cette page dit ce qui a été mesuré, comment les messages attendent, quels réglages changer et comment refaire les mesures. Elle ne donne pas de nombre de personnes par serveur : cela dépend surtout de **la vitesse de votre modèle**.

## Ce qui décide de l'attente

Un tour (un message et sa réponse) occupe une **place** jusqu'à la fin de la réponse, outils compris. Pendant qu'il attend une personne (un accord, une question), il rend sa place, puis en reprend une avant de continuer. `tools.max_concurrent_turns` fixe le nombre de places : 2 par défaut, 64 au plus.

*Réglages › Système › Docteur* avertit quand au moins trois réponses ont attendu une minute ou plus une place dans la dernière heure.

Quand les places sont prises, les messages attendent. Les personnes passent à tour de rôle : une place libérée va à celle qui a le moins de réponses en cours, puis à celle qui attend depuis le plus longtemps ; dix conversations d'une personne ne font donc pas attendre les autres derrière elles. Une personne seule sur le serveur utilise toutes les places. (Ce à quoi quelqu'un vient de répondre passe toujours d'abord, et les tâches planifiées en dernier.) Un message qui attend dit combien sont servis avant lui, jamais de qui ils sont ; **Arrêter** le retire. L'attente se calcule par une division : avec 8 places et des réponses de 20 secondes, le serveur termine 24 réponses par minute, quel que soit son processeur. **neo est rarement la limite** : dans les mesures ci-dessous, il reste bien en dessous d'un cœur et de 150 Mio.

Pour un serveur que plusieurs personnes partagent, augmentez d'abord les places :

```yaml
tools:
  max_concurrent_turns: 16   # tours à la fois (1..64)
  max_waiting_turns: 100     # messages qui peuvent attendre une place (1..1000)
```

Vérifiez que votre fournisseur accepte autant d'appels à la fois, et suivez la mémoire : de longues conversations et de gros fichiers pèsent plus que les échanges courts de ces tests. Au-delà de 300 Mio, le serveur refuse de nouveaux tours tant que sa mémoire n'est pas redescendue.

## Qui passe d'abord

1. **Ce à quoi quelqu'un vient de répondre** : une conversation, un salon ou un fil Slack ou Teams reprend après un accord ou une question. Si aucune place n'est libre, la conversation dit qu'elle en attend une.
2. **Ce que quelqu'un attend** : un message, et les résultats des sous-agents qui reviennent dans une conversation. Dans l'ordre d'arrivée.
3. **Le reste** : tâches planifiées, Kanban, salons et appels de l'[API](api.md). Dans l'ordre d'arrivée, et seulement quand personne des deux premiers groupes n'attend.

Un tour commencé n'est jamais arrêté pour en laisser passer un autre. Un serveur utilisé sans pause fait donc attendre ses tâches planifiées : donnez-lui plus de places.

## Quand il y a trop de messages

Rien ne grossit sans limite :

| Ce qui attend | Limite | Au-delà |
|---|---|---|
| Les messages qui attendent une place | `tools.max_waiting_turns` (100) | refusés aussitôt, avec une explication ; rien n'est écrit |
| Les tâches planifiées et les autres tours de fond | autant, comptés à part | l'exécution est marquée en échec et dit que le serveur est occupé |
| Les tours qui attendent une personne sans place | 8 par place (16 par défaut) | le tour garde sa place pendant l'attente |
| Le texte envoyé à une conversation qui répond déjà | 1 Mio par conversation | refusé, avec une explication |
| Les messages qui attendent dans un salon | `rooms.max_pending_per_room` | refusés |

Un message accepté n'est pas abandonné : si le serveur est plein ou manque de mémoire quand son tour vient, il attend.

## Mesures

Toutes les personnes écrivent au même moment, puis de nouveau dès que la réponse est là : bien plus que dans la réalité. Le modèle est simulé, avec environ un quart de seconde par réponse, pour mesurer neo lui-même. **Avec un vrai modèle, les réponses durent plus longtemps, et l'attente aussi.**

<!-- measures -->
Machine : 4 × AMD EPYC 9V45 96-Core Processor, 16 Gio (un runner GitHub), qui fait aussi tourner le modèle simulé et PostgreSQL 16.

Conversations, avec SQLite :

| Personnes qui écrivent à la fois | Places | Attente : médiane / 95 % / 99 % (s) | Tours par seconde | Processeur (% d'un cœur) | Mémoire (Mio) |
| --- | --- | --- | --- | --- | --- |
| 10 | 2 | 1,0 / 1,0 / 1,0 | 7,7 | 3 | 107 |
| 25 | 2 | 2,8 / 3,1 / 3,1 | 7,8 | 3 | 112 |
| 50 | 2 | 6,2 / 6,2 / 6,2 | 7,8 | 3 | 114 |
| 100 | 2 | 12,6 / 12,6 / 12,6 | 7,8 | 3 | 124 |
| 10 | 8 | 0,0 / 0,3 / 0,3 | 25 | 7 | 110 |
| 25 | 8 | 0,5 / 0,8 / 0,8 | 27,8 | 8 | 112 |
| 50 | 8 | 1,3 / 1,5 / 1,6 | 29,4 | 9 | 115 |
| 100 | 8 | 2,9 / 3,1 / 3,1 | 30,8 | 11 | 123 |
| 10 | 32 | 0,0 / 0,0 / 0,0 | 40 | 11 | 105 |
| 25 | 32 | 0,0 / 0,0 / 0,0 | 83,3 | 21 | 114 |
| 50 | 32 | 0,0 / 0,3 / 0,3 | 90,9 | 22 | 118 |
| 100 | 32 | 0,6 / 0,7 / 0,8 | 100 | 23 | 128 |

Les autres scénarios. La durée d'un tour se partage entre l'attente, le modèle, les outils et la personne qui donne son accord (0,1 s ici) :

| Scénario | Personnes | Places | Attente, 95 % (s) | Modèle, 95 % (s) | Outils, 95 % (s) | Sous-agents, 95 % (s) | Total, 95 % (s) | Échecs |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Un modèle qui met 2 s à commencer | 50 | 8 | 13,5 | 2,3 |  |  | 15,8 | 0 |
| Un modèle qui met 2 s à commencer | 50 | 32 | 2,3 | 2,3 |  |  | 4,6 | 0 |
| Un outil, puis une commande à accepter | 10 | 8 | 0,3 | 0,4 | 0,2 |  | 0,9 | 0 |
| Un outil, puis une commande à accepter | 50 | 8 | 2,5 | 0,4 | 0,2 |  | 3,1 | 0 |
| 10 autres conversations attendent un accord | 10 | 2 | 1,0 | 0,3 |  |  | 1,3 | 0 |
| Trois sous-agents chacun | 10 | 8 | 0,3 | 0,6 | 0,0 | 3,3 | 4,2 | 0 |
| Trois sous-agents chacun | 25 | 8 | 0,7 | 0,6 | 0,0 | 8,2 | 9,5 | 0 |
| Un salon de deux agents chacun | 10 | 8 |  |  |  |  | 1,9 | 0 |
| Un salon de deux agents chacun | 25 | 8 |  |  |  |  | 4,2 | 0 |
| 15 tâches planifiées en même temps | 10 | 2 | 1,0 | 0,3 |  |  | 1,3 | 0 |
| PostgreSQL | 10 | 8 | 0,3 | 0,3 |  |  | 0,6 | 0 |
| PostgreSQL | 100 | 8 | 3,2 | 0,3 |  |  | 3,5 | 0 |
| PostgreSQL qui coupe les connexions toutes les 0,5 s | 50 | 8 | 1,6 | 0,3 |  |  | 1,9 | 2 |
| De la place pour 12 messages seulement | 50 | 2 | 1,3 | 0,3 |  |  | 1,6 | 76 |

- **Arrêter** : 100 personnes qui appuient sur Stop en même temps ont toutes leur réponse en moins de 0,1 s.
- **Trop de messages** : avec de la place pour 12 messages, 76 sur 100 sont refusés, tous avec l'explication ; les autres ont leur réponse.
- **Tâches planifiées** : lancées juste avant que 10 personnes écrivent, 13 sur 15 attendent que tout le monde ait sa réponse ; aucune n'est perdue.
- **Connexions coupées** : neo les rouvre. Seuls échouent les tours qui utilisaient la base à cet instant.
<!-- /measures -->

## Limites par personne et pour le serveur

Ce qu'une personne fait est compté pour elle : une personne à sa limite n'en bloque jamais une autre. Une limite plus large pour tout le serveur le protège ; les administrateurs sont prévenus (notification et entrée d'audit `limit.near`) quand 80 % en sont utilisés. En mode `personal`, où tout le monde est la même personne, la limite d'une personne s'applique. Un refus dit à qui est la limite, sa valeur et quoi faire.

| Limite | Par personne | Tout le serveur | Au-delà |
|---|---|---|---|
| Appareils qui reçoivent les notifications | 32 | 2 000 | refus : en retirer un. Les appareils d'un compte fermé sont retirés |
| Messages de l'agent sur le téléphone (`send_message`), par heure | 30 (10 par conversation) | 600 | refus : l'agent le dit dans sa réponse |
| Voix (`text_to_speech`), appels par heure | 60 (et par conversation) | 1 200 | refus : réessayer plus tard |
| Tâches annexes en même temps (`/btw`, arrière-plan, comparaisons) | 8 | 32 | refus : attendre la fin de l'une d'elles |
| Autorisations de connecteur en cours | 4 (une par connecteur) | 32 | refus : en finir ou en fermer une |
| Déclenchements d'automatisations, par heure | — | `automations_per_hour` (30) | écarté, écrit dans les notifications et compté dans `neo_automations_skipped_total` |

## Limites connues

- **Un tour qui attend une personne** utilise encore de la mémoire, et compte parmi les messages acceptés (`tools.max_waiting_turns`) jusqu'à sa fin.
- **Les sous-agents** de tout le serveur font 2 appels au modèle à la fois par défaut (`delegation.llm_concurrency`, 16 au plus). C'est ce qui ralentit les sous-agents de nombreuses personnes, pas les places.
- **Les salons** ont aussi leur propre limite : `rooms.max_concurrent_turns` (3 par défaut, 8 au plus). Un accord qui attend dans un salon occupe l'une de ces places : des cartes oubliées peuvent donc arrêter les autres salons, mais rien d'autre.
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
