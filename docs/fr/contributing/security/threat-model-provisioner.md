# Modèle de menace : le service de provisionnement (`neo-provisioner`)

Contexte : `docs/fr/contributing/notes/workspaces.md`. Avec un démon d'outils par profil, chaque profil a besoin d'un
utilisateur Linux et d'une socket. Un humain peut les créer (`neo-provision-profile`, root) ; ce service permet
au **serveur** de le demander pour un profil nouvellement utilisé, sans donner de privilège au serveur lui-même.

## Ce qu'on protège

Le système d'outils repose sur la règle : **aucun utilisateur n'a de capacité** (`CapabilityBoundingSet=` vide), et
le serveur (`neo`) ne peut ni créer d'utilisateur, ni lire les fichiers des outils. Ce service est le SEUL
composant root du dispositif ; il ne doit pas rouvrir ce que cette règle ferme.

## Attaquant considéré

Un serveur `neo` **compromis** (injection dans l'app, plugin hostile, faille mémoire) qui parle librement à la
socket du service. C'est le cas qui compte : le service existe précisément pour lui répondre.
Hors périmètre : un attaquant déjà root ; un attaquant qui contrôle `neo-tools` ou un profil (il ne peut pas
ouvrir la socket : droits 0600 et `SO_PEERCRED`).

## Ce qu'il peut obtenir (et la borne)

| Capacité de l'attaquant | Garde-fou | Effet résiduel |
|---|---|---|
| Choisir ce qui est exécuté | Il ne donne qu'un **nom** ; le service lance UN script, chemin absolu fixé dans l'unité, sans shell, environnement vidé, arguments = `[--disable] <nom>` | aucun |
| Choisir shell, dossier personnel, uid, groupes | Fixés par le script (`useradd --system`, `nologin`, `profiles/<nom>`, groupe propre) | aucun |
| Injection par le nom (`../`, `;`, espace, saut de ligne) | Alphabet `[a-z0-9][a-z0-9_-]{0,19}`, pas `default`, validé par le service ET par le script ; la demande est un JSON à **exactement** deux clés, 256 octets au plus | aucun |
| Prendre le nom d'un compte existant | Un utilisateur `neo-p-<nom>` qui n'est pas « le nôtre » (uid hors 100–999, autre dossier, vrai shell) n'est **jamais touché** (`name_taken`) ; le script refuse aussi | aucun |
| Créer des utilisateurs en masse | Plafond de profils provisionnés (`--max-profiles`, 32) et de débit (`--max-per-minute`, 10, fenêtre d'une minute, compteur verrouillé) | au plus 32 comptes système inertes, noms prévisibles |
| Détruire des données | Aucune suppression : l'opération inverse (`disable`) arrête et désactive la socket ; retirer un utilisateur ou ses fichiers reste un acte root (`neo-provision-profile --remove`) | un démon arrêté (refus de service d'un profil) |
| Saturer le service | Une demande par processus, `MaxConnections=4`, délai de lecture 5 s, `RuntimeMaxSec=60`, script borné à 30 s | un service lent, sans effet sur le reste |
| Usurper le serveur côté pair | `SocketUser=neo` 0600 + `SO_PEERCRED` : l'uid du pair doit être celui de `neo` (relu dans `/etc/passwd`) | aucun |

Le service ne journalise jamais le contenu d'une demande, seulement « ok » ou « refusé ou échoué ».

## Durcissement du processus root

`NoNewPrivileges`, capacités limitées à celles de `useradd` et `install -o` (`CHOWN`, `DAC_OVERRIDE`, `FOWNER`,
`FSETID`, `SETUID`, `SETGID`, `AUDIT_WRITE`), `ProtectSystem=strict` avec seulement `/etc`, `/var/lib/neo-tools` et
`/run` en écriture, `ProtectHome`, `PrivateTmp/Devices/Network`, `RestrictAddressFamilies=AF_UNIX`,
`RestrictNamespaces`, `MemoryDenyWriteExecute`, `LockPersonality`. **Ces directives n'ont pas été exécutées sous
systemd** (pas de systemd dans l'environnement de développement) : à valider sur le VPS, et à relâcher une à une,
jamais en désactivant le service entier, si `useradd` ou `systemctl enable` échoue.

## Risque résiduel assumé

1. **Création de comptes système inertes**, jusqu'au plafond, avec des noms que l'attaquant choisit dans l'alphabet
   permis. Ils ne se connectent pas (`nologin`), n'ont aucun droit, et n'appartiennent à aucun autre groupe.
2. **Arrêt d'un démon de profil** (`disable`) : déni de service ciblé. Il se relance au prochain appel d'outil de ce
   profil (le provisionnement est idempotent), dans les limites de débit.
3. **Le script est du shell root** (`neo-provision-profile.sh`) : il ne reçoit que le nom validé, mais une faille
   de ce script serait une faille root. Il est court, relu, et teste lui-même le nom et le compte existant.
4. **Compromission du service lui-même** : il a la capacité de changer des propriétaires de fichiers et d'écrire
   `/etc/passwd`. D'où sa petite taille (un binaire et un module d'environ 400 lignes), l'absence de réseau et de dépendance au
   serveur, et le fait qu'il n'est activé que par `install.sh`. Il est actif **d'office**
   (un compte par agent) ; `--single-tools-daemon` s'en passe.

## Désactivation

Avec `--single-tools-daemon`, le service est installé mais **inactif** (aucune socket n'écoute). Le retirer :
`sudo systemctl disable --now neo-provisioner.socket` ; le provisionnement manuel reste possible.
Côté serveur, sans `tools.provisioner_socket`, rien n'appelle le service.

## Tests

`crates/tools/tests/provisioner.rs` (garde-fous de la logique avec un lanceur factice : noms, clés, comptes qui ne
sont pas les nôtres, plafonds de profils et de débit ; et le binaire sur une vraie socket : pair refusé, ligne
trop longue, nom hostile qui n'atteint jamais le script) ; `crates/tools/tests/client_per_profile.rs` (provisionnement
au premier appel, refus mémorisé, retrait) ; `scripts/test-install-dry-run.sh` (plan, durcissement de l'unité).
