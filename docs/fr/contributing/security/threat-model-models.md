# Modèle de menace : modèles par profil

Date : 2026-11-19. Complète `threat-model-profiles.md` (droits par profil). Un profil (un « bot ») peut être limité à une liste de modèles ; le routage par usage et le secours élargi ne doivent pas permettre de contourner cette liste ni d'envoyer une clé d'API ailleurs que chez un provider déjà configuré.

## Ce qui change la surface
| Élément | Risque | Garde |
|---|---|---|
| `routing.<usage>` (config.yaml) | désigner un modèle ou une URL arbitraire | la valeur est un ALIAS déclaré dans `models` (validé au chargement, comme `default_model`) ; jamais une URL, un identifiant fournisseur ni un provider libre ; la section est au plancher de l'outil `config` (l'agent ne la modifie pas) |
| `fallback.*`, `models.<n>.fallback_on` | un secours qui masque une clé périmée ; une boucle de requêtes | `auth` et `context_exceeded` ne sont PAS dans les déclencheurs par défaut ; chaque modèle n'est essayé qu'une fois par appel, au plus `max_switches` (≤ 4) bascules ; seule la liste du modèle demandé est suivie ; `fallback` est au plancher de l'outil `config` |
| `models.allowed` d'un profil | un profil qui prend un modèle plus puissant (ou plus coûteux) que ce que l'administrateur lui a donné | surcharge de profil AU PLUS aussi ouverte que le global : alias déclarés seulement, liste non vide, sans doublon ; refusée à l'écriture (`profiles.configure`, `permissions_error`) comme à la lecture (la session n'est pas créée) ; gelée avec la session (`sessions.policy_json`) comme les [droits par profil](threat-model-profiles.md) ; au plancher de l'outil `config` (le fichier d'un profil n'est pas atteint par l'agent) |
| Secours d'une session limitée | un secours qui sort de la liste du profil | le routeur filtre la chaîne avec la liste de la session à CHAQUE appel (tours, résumés, titres, triage) : un modèle hors liste n'est ni demandé ni utilisé en secours ; une session dont le modèle sort de la liste est refusée avant toute requête (`NotAllowed`) |
| Cooldown (refroidissement) | déni de service par une panne provoquée ; mémoire non bornée | en mémoire, une entrée par alias déclaré au plus, 0..=600 s, effacé à la première réussite ; si tous les modèles d'une chaîne sont en refroidissement la chaîne entière est retentée (jamais de refus) |
| Reprises après une panne passagère | un fournisseur qui fait attendre ou payer sans fin | 0..=5 essais, avant le premier mot de la réponse seulement ; l'attente demandée par le fournisseur est plafonnée (`rate_limit_max_wait_secs`) ; arrêter le tour coupe l'attente ; chaque fournisseur a sa limite de silence (`timeout_s`, 5..=900) |
| Secours écarté | un secours qui perd une partie de la requête sans le dire | fenêtre, images ou outils manquants : sauté, avec la raison au journal (`model_fallback.rs`) |
| Événement de bascule | fuite d'un secret ou d'un contenu | `status.update` `kind: fallback` avec les NOMS d'alias et un mot fixe de raison ; le journal ne porte jamais d'identifiant fournisseur, d'URL, de clé ni de texte d'erreur |

## Règles
- **Plus strict seulement.** Une liste ne peut qu'enlever des modèles au global. Absente : tous les modèles déclarés. Vide : refusée (le profil ne pourrait plus répondre). La politique de repli (override illisible) ferme tout : `allowed_models = []`.
- **Une seule porte de résolution.** `aux_model::resolve_model_for` : chaque étage (créneau, routage, objet, défaut du profil, défaut global) est ignoré s'il n'est pas permis au profil ; en dernier recours, le premier modèle de la liste. Une surcharge EXPLICITE refusée (tâche Kanban, job cron, `config.set model`, `/api/model/set`, créneau auxiliaire) est une ERREUR claire, jamais un repli silencieux.
- **Pas de jonglerie de casse ou d'identifiant.** `FAST`, `fast ` (espace), `https://…`, un identifiant brut inconnu ne sont jamais permis ; l'identifiant fournisseur d'un alias PERMIS l'est (sessions anciennes qui mémorisent l'identifiant brut), et s'enregistre sous son alias.
- **Gel.** Resserrer ou élargir la liste d'un profil ne change pas ses sessions déjà ouvertes (comme ses autres droits). Une session créée avant cette politique, sans politique gelée, lit la liste actuelle de son profil à chaque usage.

## Surface d'écriture
| Canal | Qui | Garde |
|---|---|---|
| édition à la main de `profiles/<id>/config.yaml` (`models.allowed`) | l'administrateur | validé à chaque résolution |
| `profiles.configure` `{permissions: {models: {allowed}}}` (`null` efface) | l'app authentifiée (humain) | validé AVANT l'écriture ; le `default_model` du profil doit rester dans la liste |
| `/api/model/set` (principal, créneau auxiliaire) | l'app authentifiée | modèle déclaré ET permis au profil |
| `config.set model` / `session.mutate model` | l'app authentifiée | modèle permis à la session (liste gelée) ; stocké sous son alias |
| tâche Kanban `model_override` | app (REST, refusé à la création) ou agent (outil, refusé au démarrage du worker) | modèle déclaré ET permis au profil assigné |
| outil `config` de l'agent | agent | `routing`, `fallback`, `profiles.*` au plancher |
| `POST /api/model/declare` (WebUI : « Ajouter un modèle ») | l'app authentifiée (humain) | n'ajoute qu'une entrée de `models` sur un provider DÉJÀ déclaré ; alias valide et libre, modèle non déjà déclaré, config revalidée avant écriture, `config.yaml.bak`, écriture atomique ; pas de provider, d'URL ni de clé ; prend effet au redémarrage |
| `GET /api/model/catalog` | l'app authentifiée (humain) | lit `{base_url}/models` d'un provider déclaré seulement, avec sa clé, sans redirection, 15 s, 8 Mio ; jamais le corps d'une erreur ; ne touche à aucun état |

## Résiduel accepté
1. `models.<n>.fallbacks` et `models.<n>.fallback_on` restent modifiables par l'outil `config` (avec carte d'approbation) : l'agent peut changer l'ordre des secours d'un modèle DÉCLARÉ, jamais en ajouter un hors des déclarés, et la liste d'un profil limité continue de filtrer.
2. Un modèle de secours peut avoir un provider (donc une clé d'API) différent de celui du modèle demandé : les deux sont déclarés dans `config.yaml` par l'administrateur ; aucune clé n'est envoyée à un provider non déclaré.
3. Le cooldown est par processus et par alias : il n'est pas partagé entre sessions d'identités différentes (une panne d'un modèle les concerne toutes, c'est voulu) et ne survit pas à un redémarrage.
4. Les usages `vision`, `session_search`, `skills`, `mcp`, `approval`, `voice` sont acceptés par le schéma mais sans effet : aucune fonction du serveur ne les lit encore. Quand `approval` sera câblé, il devra rester soumis à la même liste permise (elle est déjà appliquée par `resolve_model_for`).
5. Les tâches créées par l'agent (`kanban_create`) ne sont vérifiées qu'au démarrage du worker (pas de profil connu à la création par l'outil).
