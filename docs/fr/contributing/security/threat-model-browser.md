# Modèle de menace : le navigateur de l'agent (`browser`)

Réglage et installation : [docs/fr/config.md](../../config/web-and-screen.md#webbrowser--un-navigateur-pour-lagent). Code : `crates/tools/src/daemon/browser/` (démon), `crates/server/src/agent_tools/browser.rs` (cartes). Tests, avec un vrai Chromium : `crates/tools/tests/browser.rs`.

Ce qui change avec un navigateur : la page **exécute du code** et choisit ce que le modèle lit, et l'agent **agit** sur des sites. On suppose la page hostile, le modèle trompé par elle, et Chromium faillible.

| Menace | Réponse |
|---|---|
| **La page vise le réseau interne** (loopback, métadonnées cloud, réseau privé, tailnet), par une redirection, un script, une image, un WebSocket ou du WebRTC | Chromium tourne dans un espace de noms réseau vide. La seule sortie est le proxy du démon, qui résout les noms lui-même et n'accepte que des adresses publiques, en 80 et 443. Cela ne dépend ni de la page ni du bon comportement de Chromium |
| **Contourner `web.policy` ou `tools.network`** par une sous-ressource | Même proxy : chaque hôte de chaque requête est jugé. Règles changées en cours de route : le navigateur est fermé et relancé |
| **Une page exploite Chromium** | Son propre bac à sable reste actif (jamais `--no-sandbox` ; sans lui, il ne démarre pas), puis l'uid du démon, le cgroup et le réseau filtré. Le serveur et ses secrets sont ailleurs |
| **Vol de comptes** | Il n'y en a pas : profil vide à chaque conversation, jamais celui de la personne, effacé à la fermeture. Les services de Google de Chromium (vérification des mots de passe, dictionnaires, mises à jour) sont coupés : un test vérifie qu'il ne contacte que la page |
| **Le modèle, trompé, agit** (acheter, envoyer, supprimer) | Clic, saisie, choix et touche demandent un accord, par site au plus. Une question de la page est répondue « Annuler », sauf accord distinct |
| **Une carte qui ment** : le modèle décrit un autre élément, ou la page change après l'accord | Le texte de la carte vient de la dernière lecture faite par le démon, pas du modèle. Au moment d'agir, le démon revérifie le site, le document et la description de l'élément, et refuse sinon. Un élément recouvert n'est pas cliqué |
| **Injection d'instructions** par le texte de la page | Contenu marqué non fiable (la politique `taint` le compte comme source externe), texte invisible et caractères cachés retirés, faux numéros d'élément neutralisés |
| **Script ou commande arbitraire** | Le modèle nomme une action et un numéro. Ni JavaScript, ni commande du protocole DevTools ; celui-ci passe par deux tubes, pas par un port |
| **Épuisement** | 1 Gio, 512 tâches et 2 CPU par navigateur, 2 navigateurs par démon, 6 fenêtres, fermeture après inactivité, avec l'espace de travail et avec la connexion du serveur |

**Risques qui restent.**

- **Une ouverture peut faire sortir des données dans l'URL**, sans carte, comme `web_fetch`. `web.policy.allow` ou `tools.network: allowlist` ferment cette voie.
- **Même uid que les commandes de l'agent** : une commande approuvée peut lire le profil d'un navigateur ouvert (le contenu des sites visités pendant la conversation). `cli_run`, qui porte des secrets, est refusé tant qu'un navigateur est ouvert.
- **Les espaces de noms utilisateur** sont ouverts à toutes les commandes du démon (coût décrit dans `browser.conf.example`).
- **Un mot de passe que vous donnez à l'agent** pour se connecter à un site passe par le modèle et reste dans la conversation. Il n'y a pas de saisie qui le contourne.
