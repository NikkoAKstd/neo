# Modèle de menace : les outils dans d'autres pods (`neo-link`)

Contexte : [où tournent les commandes de l'agent](../../installation/kubernetes-tools-pods.md). Avec `tools.mode` à `separate`,
`profiles` ou `agents`, le démon d'outils quitte le pod du serveur. Deux choses apparaissent : une **liaison réseau** là où il y avait
une socket Unix, et, en mode `agents`, un composant qui **crée des pods**.

## Ce qu'on protège

- Qui parle au démon d'outils exécute des commandes **sans les validations du serveur** : c'est la règle que tenait `SO_PEERCRED`.
- Créer un pod, dans un espace de noms privilégié, peut valoir root sur le nœud (`hostPath`, `privileged`) et la lecture de tous les
  Secrets de l'espace de noms.

## Attaquants considérés

1. **Une commande de l'agent** (uid 10002, conteneur `tools`), qui cherche à atteindre un autre démon, la liaison ou le cluster.
2. **Un autre pod du cluster**, qui joint le port 7443.
3. **Un serveur compromis** (uid 10001 du conteneur `neo`), qui parle librement aux sockets de `/run/neo`.
4. **Le conteneur `agents` compromis**, avec son jeton.

Hors périmètre : un administrateur du cluster ou de l'espace de noms ; le nœud lui-même.

## La liaison

| Attaque | Garde-fou | Effet résiduel |
|---|---|---|
| Un autre pod se fait passer pour le serveur | TLS 1.3 avec certificat client **obligatoire**, de l'autorité du serveur ; `NetworkPolicy` en plus | aucun sans la clé |
| Un pod d'outils ouvre celui d'un autre profil avec sa propre clé | **Deux autorités** : le certificat des outils n'est pas de celle que les outils acceptent | aucun |
| Un pod se fait passer pour les outils | Le bout du serveur exige l'autorité des outils et le nom `neo-tools` | les pods d'outils partagent un certificat : l'un pourrait se faire passer pour un autre s'il détournait le Service (droit sur le cluster) |
| Une commande lit les clés | Elles ne sont montées que dans les conteneurs `link` et `agents` (autre conteneur, autre uid, système de fichiers en lecture seule) | aucun |
| Une commande contourne la liaison et parle au démon | Inchangé : `SO_PEERCRED`, seul l'uid 10001 est accepté, et `no_new_privs` | aucun |
| Une commande joint un autre pod d'outils | Réseau `deny` ou `allowlist` par appel ; en `deny`, la `NetworkPolicy` ferme aussi la sortie du pod | aucun |
| Saturer le port | 8 connexions par bout, 10 s pour la poignée de main ; un pod disparu est vu en une minute environ | un pair autorisé seul peut occuper les places ; un pod non autorisé, seulement là où la `NetworkPolicy` n'est pas appliquée |

## La création de pods (mode `agents`)

Le droit n'est **pas** donné au serveur : il est dans un conteneur à part (`neo-link agents`), seul à monter le jeton.

| Capacité de l'attaquant (serveur compromis) | Garde-fou | Effet résiduel |
|---|---|---|
| Choisir image, commande, volume, options | La demande est un JSON à **exactement** une clé, `profile` ; le pod vient d'un modèle de la ConfigMap, montée en lecture seule | aucun |
| Sortir du dossier des modèles (`../`) | Alphabet `[a-z0-9][a-z0-9_-]{0,19}`, ou `default` | aucun |
| Lire le jeton du conteneur voisin | Autre conteneur, pas d'espace de processus partagé | aucun |
| Créer des pods en masse | `tools.agents.max` à la fois ; un pod vit autant que la connexion qui l'a demandé | le débit n'est pas borné : au plus `max` pods, sans cesse remplacés |

| Capacité de l'attaquant (conteneur `agents` compromis) | Garde-fou | Effet résiduel |
|---|---|---|
| Créer un pod quelconque | `ValidatingAdmissionPolicy` : image, commandes, arguments, sondes, capacités, volumes **et leur emplacement** exactement ceux du chart (une sonde lance une commande ; l'espace de travail monté sur `/usr/local/bin` ferait lancer les fichiers de l'agent) ; ni `hostPath`, ni réseau ou processus du nœud, ni `privileged`, ni jeton | **avec `admissionPolicy: false`, aucun garde-fou** : il vaut alors un administrateur de l'espace de noms |
| Supprimer d'autres pods | La même politique : seulement les `neo-agent-*` | il voit la description des autres pods (les Secrets y sont nommés, pas montrés) |
| Lire les Secrets, exécuter dans un pod, modifier un pod | Pas dans le `Role` (`create`, `get`, `list`, `delete` sur `pods`) | aucun |

Rien ne reste derrière : la fin du sous-agent ferme la connexion, donc retire le pod ; le service retire au démarrage ceux d'un passage
précédent (étiquette `neo/owner`) ; le pod du serveur en est propriétaire (`ownerReferences`), le cluster les supprime avec lui ;
`activeDeadlineSeconds` en dernier recours.

Un sous-agent qui ne peut pas avoir son pod voit ses outils **refusés**, avec la raison : jamais de repli silencieux sur le pod partagé.

## Risque résiduel assumé

1. **Les sous-agents partagent les fichiers de la conversation.** Le pod isole la mémoire, les processus et `/tmp`, pas l'espace de travail :
   c'est le but de la délégation.
2. **Les clés durent dix ans** et ne sont pas renouvelées seules (procédure dans la page d'installation).
3. **Une `NetworkPolicy` n'est appliquée que si le réseau du cluster le fait.** La sécurité repose sur les certificats, pas sur elle.
4. **Le démarrage du démon demande toujours `CAP_SYS_ADMIN`**, dans chaque pod d'outils ([outils](threat-model-tools.md)). En échange, le pod
   du serveur n'en a plus besoin.

## Tests

`crates/tools/tests/link.rs` (chaque bout refuse un inconnu, un autre pod d'outils, un autre nom), `crates/tools/tests/agent_pods.rs` (un faux
cluster : le pod créé est le modèle, retiré à la fin, à l'abandon, à l'arrêt ; plafond ; profil non prévu), `scripts/test-helm-chart.sh`
(les droits rendus dans chaque mode, les deux autorités), `scripts/trials/kubernetes.sh` (dans un vrai cluster, à chaque version : un sous-agent dans son pod, et 17 pods différents du modèle refusés).
