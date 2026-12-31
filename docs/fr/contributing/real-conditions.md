# Essais en conditions réelles

Après chaque préversion et chaque version stable, GitHub installe **les fichiers publiés** sur des machines neuves, comme le ferait une personne, et s'en sert. Rien n'est compilé : ce qui est essayé est ce que les gens téléchargent.

## Lire le résultat

Le résultat est à la fin des notes de [chaque version](https://github.com/NikkoAKstd/neo/releases), sous *Tried in real conditions*, avec un lien vers toutes les étapes (en anglais).

| Résultat | Sens |
|---|---|
| ✅ passed | toutes les étapes ont réussi |
| ❌ failed | une étape a échoué ; la première est nommée, les suivantes n'ont pas été lancées |
| ⚠️ not run | la machine n'a pas démarré, ou l'essai s'est arrêté avant sa première étape |

Ce qui a été sauté est écrit à côté du résultat (« not checked: … »). Ce n'est jamais compté comme réussi.

Un échec ne retire pas la version : elle est déjà publiée. **Regardez la dernière préversion avant de publier une version stable.**

## Ce qui est essayé

| Où | Étapes |
|---|---|
| Serveur Linux, x86_64 et arm64, machine neuve | l'installation documentée ; la page web et une conversation ; une commande approuvée, lancée sous un autre utilisateur ; `install.sh check` ; `neo doctor` ; l'[isolation](../administration/verify-isolation.md) des outils ; une sauvegarde et son contrôle ; effacement complet, nouvelle installation, restauration |
| Serveur Linux, x86_64 et arm64, mise à jour | installation de la version stable précédente ; mise à jour par `neo update` ; les conversations sont gardées ; un second agent reçoit son compte, avec ses fichiers, fermés à l'autre ; [retour](../migration.md) à la version précédente |
| [docker compose](../installation/docker-compose.md), sur `localhost` | l'installation documentée avec l'image publiée ; refus sans clé d'accès, par l'adresse IP et avec un mauvais code ; le premier compte, avec le code des journaux, qui marche une fois ; une conversation et une commande approuvée ; les outils n'atteignent ni le serveur ni la page de connexion ; une personne invitée ne voit pas les conversations des autres ; conteneurs recréés, rien de perdu ; une sauvegarde. Le même essai passe sur chaque image avant qu'elle reçoive son étiquette |
| Kubernetes, dans un cluster jetable ([kind](https://kind.sigs.k8s.io)) | le chart publié de la version stable précédente, variante SSO ; une conversation ; la mise à jour ; les fichiers de l'agent gardés dans un pod neuf ; les outils passés dans leur propre pod, et un sous-agent dans le sien ; accès refusé sans connexion ; désinstallation, données gardées |
| Mac, Apple Silicon | `brew install`, `brew test`, `neo doctor`, une question dans le terminal ; l'agent au travail dans un dossier avec [`neo --tools local`](../cli.md#outils-sur-votre-machine---tools-local) : un fichier, une commande et un script, approuvés un par un, une dispersion Matrix jusqu'à son rapport, puis `Ctrl-C`, après quoi rien de ce qu'il a lancé ne reste ; la page web et une conversation, `brew uninstall` ; puis l'installation par `get.sh` |

Le modèle est un petit programme qui répond toujours la même chose (`scripts/trials/fake-model.mjs`) : ni clé, ni coût.

Une préversion n'a ni formule Homebrew ni chart publié. La formule est écrite par le même script et installée depuis un tap local ; le chart est celui des sources, avec l'image publiée.

Le test d'endurance (`nightly.yml`) tourne chaque nuit : 8000 tours, puis dix connexions à la fois. La mémoire monte jusqu'à ce que les caches soient pleins, vers le tour 5000, puis se stabilise : le test échoue au-delà de 15 Mio de croissance ensuite, de 100 Mio au repos ou de 150 Mio avec dix connexions. Le test de charge tourne avec lui : jusqu'à 100 personnes à la fois, comparées à une référence enregistrée ([capacité](../capacity.md#refaire-les-mesures)).

## Ce qui n'est pas essayé

- **Tailscale** et un vrai fournisseur d'identité : il faut un compte. L'identité qu'ils transmettent est simulée depuis la machine elle-même.
- **Un vrai modèle** : la conversation est essayée, pas la qualité des réponses ni l'API de chaque provider. [Un autre test](connector-tests.md) le fait, avec un compte de test.
- **docker compose avec un vrai domaine** : le certificat de Let's Encrypt, et une clé d'accès dans un vrai navigateur. L'essai se connecte avec une clé faite par un script (`scripts/trials/passkey.mjs`).
- **Docker Sandboxes** (`sbx`), un téléphone, un Mac Intel : voir les vérifications à la main ci-dessous.

### Vérifications à la main

À faire sur la dernière préversion, avant une version stable. Écrivez la date et la version quand c'est fait.

| Vérification | Dernière fois |
|---|---|
| [Docker Sandboxes](../installation/docker-sandboxes.md) sur un Mac : création du bac à sable depuis le kit de la release, page web, commande approuvée, mise à jour du kit | pas encore noté |
| L'interface web sur un téléphone, par Tailscale : une conversation, une approbation, une notification | pas encore noté |
| [Un message d'une vraie personne dans Teams](connector-tests.md), avec réponse et approbation, sur un neo public | pas encore |
| [La CLI](cli-checks.md) dans un vrai terminal | pas encore |

## Lancer un essai

- Sur n'importe quelle version publiée : *Actions › Real conditions › Run workflow*, avec son tag.
- Une pull request qui change `scripts/trials/` ou `trials.yml` essaie la dernière version publiée.
- Chez vous, seulement sur une machine que vous pouvez jeter : les scripts installent, effacent et désinstallent.

  ```bash
  NEO_THROWAWAY=1 WHERE="Mon serveur d'essai" SCENARIO=fresh scripts/trials/linux.sh vX.Y.Z vPRÉCÉDENTE
  ```

Une version publiée ne peut plus être corrigée. Un défaut connu, corrigé pour la suivante, est contourné dans le script, et le résultat le dit.
