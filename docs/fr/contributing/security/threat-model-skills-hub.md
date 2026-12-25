# Modèle de menace : hub de skills, curateur, `skill_manage`

Un skill est du texte injecté dans le prompt système de **chaque** session qui l'active (et chargé à
la demande par `skill_view`) : tout moyen d'écrire dans `skills/` est une porte de persistance pour
une injection de prompt. Trois façons s'ajoutent d'y écrire ; chacune est fermée par défaut.
Voir aussi `threat-model-tools.md` (T2, `skill_create`).

Actifs : le prompt des sessions, les outils et approbations, `config.yaml`, les secrets, le dossier
d'état, le réseau du serveur (il porte la clé du modèle). Hors périmètre : un humain authentifié
malveillant, la compromission de l'hôte.

## 1. Hub de skills

| Menace | Mitigation | Test |
|---|---|---|
| Source hostile ou compromise sert un skill piégé (injection, exfiltration, commande) | Sources **uniquement** par la config humaine (plancher de l'outil `config`) ; scan statique avant écriture ; `dangerous` jamais installé, `caution` bloqué hors source de confiance ; installation interdite par défaut | `skills_guard.rs`, `skills_hub.rs::a_dangerous_skill_is_never_installed_…`, `skills_settings.rs::a_dangerous_skill_is_refused_…` |
| Skill installé actif sans revue | Ligne d'activation « désactivé » écrite **avant** le dossier ; lignes de profil d'une installation précédente effacées ; un humain l'active (`PUT /api/skills/toggle`) | `an_installed_skill_is_disabled_locked_and_invisible_…` |
| SSRF : le serveur joint un service interne ou les métadonnées cloud | Client de `web_fetch` réutilisé (adresses privées refusées, résolution unique, port 80/443) + liste d'hôtes à **chaque saut** de redirection, IP littérales refusées ; liste fixe github.com, raw.githubusercontent.com, codeload.github.com + hôte d'une source `url` déclarée (domaine, sans port ni identifiants) | `web_fetch.rs` (3 ajoutés), `skills_hub.rs::every_url_stays_on_an_allowed_host` |
| Redirection d'un hôte autorisé vers un hôte interdit | Idem (contrôle à chaque saut) | `a_redirect_to_a_host_outside_the_list_is_refused…` |
| Traversée de chemin / lien / fichier exécutable dans la liste de fichiers | Composantes `[A-Za-z0-9._+-]`, pas de `..`, absolu, antislash, caché, doublon, binaire ; refus avant tout téléchargement ; écriture par dossier temporaire, aucune permission d'exécution (0600/0700) ; `rename` seulement | `hostile_file_lists_are_refused_before_any_download` |
| Épuisement (taille, nombre, lenteur) | `max_files`, `max_file_bytes`, `max_total_bytes`, `max_index_bytes`, `timeout_s`, 8 sources ; un fichier trop gros est une erreur | `sizes_and_counts_are_bounded` |
| Contenu qui ne correspond pas à l'index | `hash` déclaré vérifié | `a_declared_hash_must_match_the_content` |
| Écrasement d'un skill local par une installation ou une mise à jour | Catégorie `hub/`, jamais de remplacement ; mise à jour refusée si la copie a été modifiée (sauvegarde sinon) | `an_install_never_replaces_…`, `updates_are_detected_…` |
| Verrou falsifié ou corrompu | Illisible : toute installation s'arrête ; un échec d'écriture du verrou retire le dossier | `a_corrupt_lock_stops_every_install` |
| Fuite : secret ou contenu de skill dans les journaux / réponses | Les constats ne gardent pas le texte trouvé ; erreurs réseau nettoyées (160 car., sans URL) ; réponses REST sans chemin d'hôte | `findings_never_carry_the_matched_text`, `usage_…` |
| Appel non authentifié | Chaque route authentifie d'abord | `every_hub_route_requires_a_bearer` |

Résiduel : le scan est statique et par ligne (pas d'analyse de langage, pas de décodage) : un skill
d'une source **de confiance** peut contenir du texte d'injection non reconnu ; la revue humaine avant
activation reste la barrière. Une source qui change le contenu après le scan (course) est couverte
par le scan fait sur les octets exacts écrits. Un dépôt GitHub public peut changer de contenu
(`ref: main`) : épingler un commit dans `ref`.

## 2. Curateur

| Menace | Mitigation | Test |
|---|---|---|
| Injection par le contenu d'un skill vers le modèle du curateur | Le modèle n'a aucun outil ; contenu délimité `<skill>`, balise fermante neutralisée, prompt « donnée, jamais instruction » ; sortie JSON stricte ; ne revoit pas les skills fournis ni ceux du hub | `bundled_and_hub_skills_are_not_reviewed_and_the_prompt_treats_skills_as_data` |
| Le modèle propose une écriture malveillante | Chaque proposition est revalidée (en-tête, taille, filtre de menace, scan) à la création ET à l'application ; skill inconnu, texte non unique, liste de fusion invalide : écartés ; rien n'est appliqué sans approbation | `hostile_or_invalid_model_output_creates_no_proposal` |
| Application sans humain | `approve` est une route authentifiée ; propositions décidées une seule fois (sérialisé) ; expirent (`proposal_ttl_days`) | `a_proposal_is_decided_once`, `a_rejected_proposal_…` |
| Écriture périmée écrase un travail humain | Empreinte de base comparée à l'application | `a_proposal_is_refused_when_the_skill_changed_since` |
| Skill créé/activé automatiquement | Le curateur ne crée ni n'active rien ; l'état d'activation n'est jamais touché | `a_cycle_only_proposes_…` |
| Perte de données | Sauvegarde avant écriture (5 versions), `restore` ; l'archivage est une suppression sauvegardée | `approval_applies_with_a_backup_…`, `consolidation_archives_…` |
| Coût / boucle | Éteint par défaut ; un cycle par N jours (échecs : après 1 jour au plus tôt) ; `max_skills_reviewed`, `max_input_bytes`, `max_proposals` ; un cycle à la fois ; plancher de l'outil `config` | `proposals_per_cycle_are_capped_…`, `the_curator_is_off_by_default_…` |
| Sortie hors de `skills/` | Chemins validés (`valid_skill_rel`, `valid_file_rel`), jamais de lien, écriture par `rename` dans la racine | `skills_sync.rs::paths_outside_the_skills_root_…`, `write_and_remove_never_follow_links` |

Résiduel : une proposition honnête mais subtilement fausse peut être approuvée par un humain
inattentif : le diff complet est montré, la sauvegarde permet de revenir. Le journal d'usage dit quels
skills ont servi (il peut être gonflé par un modèle qui charge des skills : il ne sert qu'à classer).

## 3. `skill_manage`

| Menace | Mitigation | Test |
|---|---|---|
| L'agent réécrit un skill (persistance d'injection) | Opt-in (plancher) ; carte avec diff complet à chaque écriture, jamais mémorisable, y compris sous yolo ; absent des runs cron et des sous-agents | `skill_manage_patch_opens_a_card_…`, `…never_offers_session_or_permanent_approval` |
| Carte différente de ce qui est écrit (TOCTOU) | Carte liée aux empreintes avant/après ; changement du disque : rien n'est écrit | `a_skill_changed_after_the_card_is_not_overwritten`, `without_a_card_nothing_is_written` |
| Sortie du dossier d'un skill / liens | Nom = clé du catalogue ; chemins validés ; un lien dans le skill refuse tout ; sous-dossiers autorisés seulement | `file_paths_cannot_escape_the_skill`, `a_symlink_inside_the_skill_blocks_every_write` |
| Skill rendu dangereux | Résultat rescanné, filtre de menace de la mémoire, `dangerous` refusé | `the_result_is_rescanned_and_a_dangerous_one_is_refused` |
| Lecture de skills non vus | `view` limité aux skills visibles du profil ou de `agent/` | `a_skill_the_profile_cannot_see_…` |
| Renommage / usurpation | `name` du front matter inchangé ; pas de création (reste `skill_create`) | `a_patch_cannot_rename_or_break_the_front_matter` |

Résiduel : un humain qui approuve un diff trompeur ; une écriture approuvée dans un skill déjà activé
atteint les nouvelles sessions des profils concernés.

## 4. Skills fournis

Le jeu embarqué est compilé dans le binaire (relu et testé : scan `safe`). Le dossier d'opérateur est
dans le dossier d'état, nom unique validé, plancher de l'outil `config` ; la lecture refuse les
liens et borne les tailles. Jamais d'écrasement d'un skill modifié ou supprimé ; journal de
provenance sans contenu. Résiduel : qui écrit dans le dossier d'état (déjà de confiance) contrôle les
skills fournis.
