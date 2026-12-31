# Modèle de menace : la page de connexion par clé d'accès (`neo-gate`)

Périmètre : l'installation [docker compose](../../installation/docker-compose.md), soit `crates/gate` (la page de connexion), `deploy/compose/compose.yaml` (qui voit quoi) et `deploy/compose/prepare.sh`. Le serveur ne change pas : il croit l'en-tête d'identité venu de son loopback (`crates/server/src/auth/identity.rs`), comme derrière Tailscale ou un SSO.

## Ce qui a été décidé

- **La connexion vit devant le serveur**, dans un programme séparé qui n'a aucun crate interne pour dépendance. La frontière du serveur reste celle des autres modes.
- **`gate` partage le réseau du serveur, et rien d'autre** (le conteneur `shared` porte ce réseau, pour que chacun puisse redémarrer seul) : ni ses volumes, ni son compte (10005 contre 10001). Le serveur n'écoute toujours qu'en loopback.
- **Clé perdue : un lien, pas de codes de secours.** Un administrateur en crée un depuis la page, ou quelqu'un qui a accès au serveur avec `neo-gate link NOM`. Un code imprimé est un mot de passe de plus à voler ; qui peut lancer `docker compose` a déjà tout.
- **Outils : refusés plutôt qu'affaiblis.** Jamais `privileged`, ni la socket de Docker. Sans cgroup v2 à confier au démon, les commandes sont refusées et les fichiers marchent. Un réseau `open` n'existe pas ici.

## Menaces et parades

Les tests sont ceux de `crates/gate/tests/gate.rs`, sauf mention contraire ; « essai » désigne `scripts/trials/compose.sh`.

| Menace | Parade | Test |
|---|---|---|
| Un inconnu arrive avant vous et crée le premier compte | Il faut un code de 100 bits, écrit dans les journaux ; il vaut 24 heures et une fois, consommé dans la transaction qui crée le compte. Un redémarrage annule le précédent | `nobody_creates_the_first_account_without_the_code_and_it_works_once` |
| Une requête se dit quelqu'un (`X-Forwarded-User`, `x_forwarded_user`, `Tailscale-User-Login`) | Ces en-têtes sont retirés, sous toutes leurs écritures, puis posés d'après la session | `the_server_is_told_who_signed_in_and_nothing_the_browser_claims`, essai |
| Un site hameçon récupère la connexion | Une clé d'accès ne répond qu'au domaine pour lequel elle a été créée ; l'origine et le site sont vérifiés ici aussi | `a_passkey_answer_that_is_not_for_here_and_now_is_refused` |
| Une réponse est rejouée, ou la clé copiée | Un défi sert une fois, 5 minutes au plus ; un compteur qui n'avance pas est refusé | même test |
| Un téléphone déverrouillé suffit | La vérification de la personne (empreinte, visage, code) est exigée à chaque connexion | même test |
| Un site ouvert dans le navigateur agit à votre place | Cookie `__Host-`, `HttpOnly`, `SameSite=Lax` ; `Origin` vérifié pour ce qui modifie et pour les WebSockets | `another_site_cannot_act_through_the_browser` |
| Un nom étranger pointe vers le serveur (DNS rebinding) | Seul le domaine déclaré est servi | même test |
| Une page affichée par neo, sur la même origine, ajoute une clé ou invite quelqu'un | Ces actions demandent une clé d'accès utilisée depuis moins de 5 minutes ; la page de compte ne se met pas dans un cadre | `only_an_administrator_with_a_recent_passkey_manages_people` |
| Un membre se donne plus de droits | Le rôle vient du compte, transmis comme groupe ; seul un administrateur invite, et personne ne change son propre rôle | même test |
| Un accès retiré continue sur ce qui est déjà ouvert | Les réponses longues et les WebSockets revérifient leur session toutes les 5 secondes | `an_open_connection_ends_with_its_session` |
| Un administrateur supprimé garde une invitation pour plus tard | Sa suppression annule les invitations en attente | `a_removed_administrator_leaves_no_invitation_behind` |
| Quelqu'un devine un code ou noie le service | 20 essais par minute et par adresse (celle qu'écrit la façade HTTPS), un /64 comptant pour une ; 4096 défis en attente au plus | `attempts_are_limited_for_each_address` |
| La base de `gate` est lue | Sessions et codes n'y sont que sous forme d'empreintes SHA-256 ; les clés d'accès n'y ont que leur partie publique | `nothing_kept_opens_a_session` |
| Un objet CBOR malformé | Lecture bornée : profondeur, longueurs, clés en double ; aucune allocation d'après une longueur annoncée | `src/webauthn.rs`, `cbor_refuses_what_it_cannot_bound` |
| Les commandes de l'agent joignent le serveur ou la page de connexion | Autre conteneur, autre réseau, aucun volume commun sauf la socket ; par défaut, aucun réseau du tout | essai |

## Risques acceptés

- **Qui administre Docker sur la machine administre neo** : il peut lire les volumes et créer un lien pour n'importe quel compte.
- **Le conteneur `tools` démarre avec `CAP_SYS_ADMIN`**, sans les profils seccomp et AppArmor de Docker, pour confier son cgroup au démon et créer les espaces de noms des commandes. Il abandonne ces droits avant de lire quoi que ce soit de l'agent. Une faille du noyau reste plus exposée qu'avec le [serveur Linux](threat-model-tools.md), dont systemd filtre aussi les appels.
- **Les 5 minutes qui suivent une connexion** : un script de la même origine pourrait agir pendant ce temps. Les pages produites par l'agent sont déjà isolées de cette origine ([interface web](threat-model-web.md)).
- **Une clé synchronisée vaut ce que vaut le compte qui la synchronise** (iCloud, Google, gestionnaire de mots de passe). Son compteur reste à 0 : une copie ne se voit pas.
- **L'attestation n'est pas lue** : neo ne sait pas quel modèle de clé vous utilisez, et n'en exige aucun.
- **Le même nom redonne les mêmes conversations** : la page le dit avant de supprimer quelqu'un.
