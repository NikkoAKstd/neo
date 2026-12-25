# Modèle de menace : coffre de secrets, masquage, sites et hooks

Complète les autres [modèles de menace](README.md). Fonctionnalités : coffre de secrets, masquage, politique de sites, hooks.

## Biens à protéger

Clés d'API des providers et des services, secrets de signature des webhooks, jetons des commandes à
identifiants, la clé du coffre, le contenu du coffre.

## Acteurs

- Le modèle (et le contenu hostile qu'il lit : pages web, fichiers, sorties d'outils) : non fiable.
- L'application authentifiée (l'humain) : peut écrire des secrets déclarés, jamais les relire.
- Un autre utilisateur de la machine : ne doit lire ni le coffre ni sa clé.
- Un processus du démon d'outils (commandes du modèle) : ne doit atteindre ni le coffre ni la clé.

## Menaces et parades

| # | Menace | Parade | Test |
|---|---|---|---|
| 1 | Lecture du coffre au repos | AES-256-GCM, nonce neuf par écriture, en-tête authentifié, fichier 0600, propriétaire vérifié, lien refusé (`O_NOFOLLOW`) | `vault::a_secret_round_trips_...`, `every_write_uses_a_fresh_nonce`, `a_vault_file_open_to_others_or_a_link_is_refused` |
| 2 | Clé à côté du chiffré | clé refusée dans le dossier de données et le home ; fichier 0600/0400, régulier, propriétaire ; aucune clé par défaut ni dérivée d'un secret faible | `vault::the_key_file_*` |
| 3 | Altération ou rejeu d'un coffre | AEAD ; un coffre indéchiffrable n'est JAMAIS réécrit | `vault::a_tampered_*`, `a_new_process_reads_...` |
| 4 | Écriture d'un nom arbitraire (`PATH`, `LD_PRELOAD`) par la route | seules les variables DÉCLARÉES par `config.yaml` ; noms réservés refusés ; valeurs bornées | `vault_rest::only_declared_...` |
| 5 | Relecture d'un secret par l'API | `GET` ne renvoie jamais une valeur (`••••` fixe), pas de `reveal`, une réponse d'erreur ne cite jamais la valeur ; un aperçu masqué renvoyé est refusé | `vault_rest::*` |
| 6 | Le modèle lit ou écrit le coffre ou `config` pour le désarmer | aucun outil d'agent ; `vault`, `security`, `hooks`, `web` au plancher ; `vault.enc` et `vault.key` fichiers sensibles | `b_security_config::the_agent_config_tool_...`, `sensitive` |
| 7 | Le démon hérite de la clé | le serveur ne lance aucun processus ; `env_clear` dans `shell_exec`/`execute_code` ; la clé n'est que dans l'environnement du serveur ou un fichier hors données | revue |
| 8 | Secret dans une sortie d'outil (`cat .env`, erreur d'API) qui atteint le modèle, l'app ou la base | masquage des valeurs connues et des formes AVANT le cap, la base, les événements et le modèle | `tool_redaction::*` |
| 9 | Secret dans un journal ou un corps d'erreur REST | `Logger` et `RestError` masquent les formes | `log::redaction_tests`, `rest::redaction_tests` |
| 10 | ReDoS ou coût non borné du masquage | moteur `regex` (linéaire), 4 Mio au plus, reste remplacé par un marqueur | `redact::pathological_inputs_...`, `a_text_over_the_bound_...` |
| 11 | Jeton coupé par un caractère invisible | retrait des invisibles et des séquences d'échappement avant l'examen | `redact::invisible_characters_...` |
| 12 | Contournement du filtre d'hôtes par casse, point final, IDN, sous-domaine piégé (`example.com.evil.org`), autorité ambiguë (`\`, `%`, espace) | normalisation, frontière de composant, échec fermé quand l'autorité est ambiguë ; l'hôte analysé par la crate `url` fait foi dans le démon | `site_policy::*` |
| 13 | Redirection vers un site refusé | rejugée à chaque hop AVANT le DNS ; jamais mis en cache | `site_policy_fetch::*` |
| 14 | Le modèle désactive la politique en envoyant son propre `site_policy` | valeur du modèle retirée ; le serveur pose la sienne | `site_policy_proxy::*` |
| 15 | Hook écrit par le modèle | `hooks` est déclaré par l'humain, au plancher ; aucun outil ne l'écrit | `b_security_config::hooks_are_...` |
| 16 | Hook qui s'exécute dans le serveur | exécuté par le démon, sous `shell_exec` (utilisateur, cgroup, réseau, délai, sortie bornée) | `hooks::*` |
| 17 | Hook lent ou en échec qui bloque ou arrête un tour | délai 1..=30 s ; informatifs lancés sans attendre (4 à la fois) ; pre : délai = refus par défaut | `hooks::a_hook_that_times_out_...` |
| 18 | Secret dans l'entrée d'un hook | arguments masqués, 8 Kio, sortie masquée ; `cwd` = nom de racine virtuel, jamais un chemin hôte | `hooks::a_pre_hook_that_exits_non_zero_...` |
| 19 | Un hook `pre_tool_call` réécrit les arguments pour contourner l'approbation, le plancher ou une politique du serveur | réécriture refusée sauf `hooks.allow_modify` (faux par défaut) ET profil qui le permet ; jamais crue : `prepare_args` repose `net`/`hroots`/`proc`/`fp`/`site_policy`, puis arguments requis, carte, plancher, masquage ; non-objet, taille bornée ; l'appel porte une note de réécriture | `hooks_directives::a_rewrite_*` |
| 20 | Un hook mal écrit « escalade » (`approve`) ou répond du JSON cassé et laisse passer l'appel | `approve` = refus ; sortie qui commence comme un objet JSON sans en être un = hook muet (`on_timeout`, `deny` par défaut) | `hooks_directives::a_hook_that_prints_a_block_decision_...` |
| 21 | Un hook élargit les droits d'un profil (réseau, dossiers) | le hook tourne sous `net_for`/`grants_for` de la session (le plus strict) ; un profil ne peut que restreindre (`informative`, `modify`, `on_timeout`, `timeout_s`), jamais ajouter un hook ni retirer un garde-fou | `hooks_directives::a_hook_runs_under_the_stricter_network_...`, `profile_policy::a_profile_can_restrict_hooks_...` |
| 22 | Un hook reçoit l'identité d'une tâche qui n'est pas la sienne | `kanban_task_id` : tâche possédée par la session (worker en cours), vide pour un sous-agent et une session sans tâche | `hooks_directives::kanban_task_id_is_...` |
| 23 | Regex de `matcher` coûteuse (ReDoS) ou invalide | moteur `regex` (linéaire, taille bornée), 256 octets, refus à la lecture | `core::hooks::tests::*`, `b_security_config::hooks_are_validated_...` |
| 24 | Un hook en échec passe inaperçu | refus = résultat d'outil visible ; échecs/abandons/réécritures journalisés (texte fixe, rang du hook, jamais la sortie ni le nom d'outil) et comptés ; hooks déclarés journalisés au démarrage | `hooks::a_failing_session_hook_never_stops_the_turn` |
| 25 | Un fournisseur de mémoire externe reçoit trop (`on_session_end`, `on_memory_write`) | identifiant seulement à la fin de session ; texte d'écriture expurgé et borné (4000) ; fournisseurs externes seulement, file bornée, délai, échec isolé ; le fournisseur HTTP n'envoie rien | `memory_provider::on_*`, `memory_provider_http::a_memory_write_...` |

## Risques résiduels et écarts assumés

- La clé du coffre dans `NEO_VAULT_KEY` est lisible par les processus du même utilisateur via
  `/proc/<pid>/environ` : préférer `vault.key_file` (0600, hors données) avec des unités systemd
  (`LoadCredential=`). Non vérifié sans systemd.
- Un secret court (moins de 6 caractères) n'est pas masqué par valeur ; un secret de forme inconnue,
  coupé par un saut de ligne ou entre deux fragments de progression n'est reconnu que par valeur connue.
- Les arguments d'appel stockés et rejoués sont ceux du modèle (non masqués) ; seuls les événements sont masqués.
- Les journaux et erreurs ne masquent que les formes (pas les valeurs connues : ils n'y ont pas accès).
- Le nom, non l'adresse, est jugé par la politique de sites. Pas de politique par profil.
- Le coffre est global (non séparé par profil). Un secret fourni par l'environnement ou `.env` masque le coffre.
- Un hook tourne sous les droits du profil de la session (réseau, racines) ; il peut lire ce que
  `shell_exec` lit sous ces droits. Pas de hook déclaré par profil, pas de réécriture de la sortie d'un outil.
- Pas de registre de consentement des hooks : le plancher de `config` et le confinement du démon en tiennent
  lieu (voir `parity-secrets-hooks.md`). Qui peut écrire `config.yaml` à la main peut déclarer un hook.
- Un hook qui réécrit voit des arguments masqués : la réécriture remplace les arguments en bloc.
- Aucune rotation de clé de coffre automatisée : changer la clé exige de ressaisir les secrets.
- Non vérifié ici (pas de systemd ni de VPS) : propriétaire et modes d'un `LoadCredential=`, cgroup réel
  d'un hook, namespace réseau du démon pour un hook.
