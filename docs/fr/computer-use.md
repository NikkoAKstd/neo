# Un écran pour l'agent (`computer`)

Certains programmes n'ont que des fenêtres : une suite bureautique, un éditeur d'images, un logiciel métier. Avec l'outil `computer`, l'agent **regarde un écran et s'en sert comme une personne** : il clique, écrit, fait défiler, appuie sur des touches.

Il a deux écrans possibles, chacun désactivé au départ :

| | Le bureau isolé | Votre ordinateur |
|---|---|---|
| **Où** | sur le serveur, un par conversation | chez vous, tant que `neo computer share` tourne |
| **Ce qu'il voit** | l'espace de travail de la conversation, les sites publics | vos fenêtres |
| **Vos comptes** | aucun | ceux qui sont ouverts |
| **Réglage** | `computer.desktop.enabled` | `computer.share.enabled` |

Pour lire ou modifier un fichier, lancer une commande ou lire une page web, l'agent a des outils plus rapides et plus sûrs. L'écran sert à ce que ces outils ne savent pas faire.

**Il faut un modèle qui voit les images.** Neo refuse l'outil aux modèles qu'il sait aveugles, et le dit. Si c'est une erreur, déclarez `supports_vision: true` sur le modèle.

## Le bureau isolé

![L'écran de l'agent, en direct à côté de la conversation : il complète un tableau dans un vrai tableur](../assets/screenshots/web/computer.png)

Demandez, par exemple : « Ouvre `ventes.csv` dans le tableur et ajoute une ligne de total en gras ».

### Suivre et prendre la main

Le volet **Écran de l'agent** s'ouvre à côté de la conversation dès que l'agent se sert de l'écran (sur téléphone, par son bouton en haut de la conversation).

- **Prendre la main** : la souris et le clavier sont à vous, l'agent attend. C'est le moyen de vous connecter à un site, ou de finir un geste délicat.
- **Rendre la main** : l'agent regarde ce qui a changé avant de continuer. Fermer le volet, ou partir plus d'une minute, rend aussi la main.
- **Fermer l'écran** : tous ses programmes s'arrêtent. Ce qui n'est pas enregistré est perdu.

![L'écran de l'agent sur téléphone, la souris et le clavier repris par la personne](../assets/screenshots/web/computer-control.png)

### Montrer une tâche

Certaines tâches se font plus vite qu'elles ne s'expliquent. Faites-la une fois vous-même sur ce bureau, et neo en fait un [skill](skills.md#1-skills).

1. Dans une conversation, **+**, puis **Montrer une tâche**. Choisissez un programme : la souris et le clavier sont à vous.
2. Faites la tâche comme d'habitude. neo retient vos gestes, et ce qu'il y avait autour de chaque clic.
3. **J'ai fini** vous montre la liste. Retirez les étapes inutiles, cachez ce qui doit rester chez vous, dites à quoi sert la tâche, puis **En faire un skill**.

L'agent regarde les images, vous demande ce qu'il ne comprend pas, et écrit le skill. Il nomme ce qui est à l'écran (« le bouton Enregistrer »), jamais une position : une fenêtre déplacée ne gêne pas.

![L'écran de l'agent : les étapes que la personne vient de montrer, à relire avant de les envoyer](../assets/screenshots/web/computer-demo.png)

- **Rien ne part avant que vous l'envoyiez.** D'ici là, les gestes ne sont que dans la mémoire du serveur. Ils disparaissent si vous abandonnez, ou si le serveur redémarre.
- **Un texte qui ressemble à un mot de passe est caché d'office.** Relisez les autres : neo ne les reconnaît pas tous. Après un texte caché ou retiré, les images sont écartées aussi, car il pourrait s'y lire ; vous pouvez en remettre une après l'avoir regardée. Les autres images montrent ce qui était à l'écran, un nom ou un montant compris.
- 60 gestes au plus. Ce qui est écrit d'une traite compte pour un.
- Cela ne concerne que le bureau isolé : neo n'enregistre jamais ce que vous faites sur [votre propre ordinateur](#votre-propre-ordinateur).

### Ce qui demande votre accord

Ouvrir un programme, cliquer, glisser, écrire, appuyer sur une touche et fermer une fenêtre. « Pour la session » vaut pour **tout ce bureau** : il est isolé, et une carte par clic ne serait plus lue. Regarder, faire défiler, attendre et changer de fenêtre ne demandent rien.

L'outil n'est pas offert aux sous-agents, et ce qui est écrit à l'écran est traité comme une donnée, jamais comme une consigne.

### Ce que contient ce bureau

- Les programmes à fenêtres installés sur la machine du démon d'outils. L'agent en voit la liste.
- Les fichiers de l'espace de travail de la conversation. Un fichier enregistré là est visible par les autres outils, et par vous.
- Un accès aux sites publics par le même proxy filtrant que le navigateur : `web.policy` et `tools.network` s'appliquent.
- Un dossier personnel vide au départ, effacé à la fermeture. Aucun compte, aucun mot de passe, aucun fichier du serveur.

Un bureau a droit à 2 Gio de mémoire. Un démon en ouvre deux à la fois au plus, et ferme celui qui ne sert plus (`computer.desktop.idle_s`, 15 minutes).

### Installation

Linux, démon d'outils systemd. Installez l'affichage virtuel et les programmes voulus :

```bash
sudo apt install xvfb libreoffice-calc libreoffice-writer gimp
sudo install -D -m 0644 deploy/neo-tools.service.d/desktop.conf.example /etc/systemd/system/neo-tools.service.d/desktop.conf
sudo systemctl daemon-reload && sudo systemctl restart neo-tools
```

Le drop-in autorise les espaces de noms qu'il faut à l'isolement, et relève la mémoire du démon. Puis, dans la configuration :

```yaml
computer:
  desktop:
    enabled: true
```

Redémarrez le serveur : le **diagnostic** des réglages (ou `neo doctor`) dit si un bureau s'ouvre, et combien de programmes il propose. L'image Docker et le déploiement Kubernetes n'embarquent ni Xvfb, ni ces programmes.

## Votre propre ordinateur

Prêtez votre écran, votre souris et votre clavier à **vos** conversations, le temps d'une tâche : remplir un logiciel métier, classer des messages, reprendre un tableau ouvert chez vous.

Le serveur doit l'accepter, une fois pour toutes :

```yaml
computer:
  share:
    enabled: true
```

Puis, sur votre ordinateur :

```bash
neo computer check                                       # ce qui serait prêté, sans rien envoyer
neo computer share --server neo.<tailnet>.ts.net         # prêter, jusqu'à Ctrl-C
neo computer share --server … --only Firefox,Numbers     # ne prêter que ces programmes
```

![CLI : neo computer share](../assets/screenshots/cli/computer-share.png)

Demandez ensuite dans une conversation, depuis n'importe où : « Sur mon ordinateur, dans Numbers, ajoute la colonne du mois de décembre ».

### Ce que l'agent voit et touche

- **Il demande.** Une première carte pour voir l'écran, puis une par programme dont il veut se servir. « Pour la session » vaut pour ce programme, dans cette conversation. Le nom du programme vient de votre ordinateur, pas du modèle.
- **Certaines fenêtres restent noires**, et tout clic y est refusé : gestionnaires de mots de passe, trousseaux et demandes de mot de passe du système, page web de neo (il pourrait s'y donner des accords).
- **Les terminaux et les réglages du système** aussi, sauf si vous les nommez avec `--only`.
- **Avec `--only`**, tout le reste est noir.
- **Les raccourcis du système** (changer de fenêtre, lancer un programme, verrouiller) sont refusés. Vous ouvrez les programmes, il s'en sert.

Ces règles sont appliquées **sur votre ordinateur**, juste avant chaque geste : si une autre fenêtre est passée devant, rien n'est fait.

### Garder la main

- **Bougez la souris** : l'action en attente n'est pas faite, et l'agent regarde de nouveau l'écran une fois que vous vous arrêtez.
- **Ctrl-C** dans le terminal, ou **Arrêter** dans la conversation : le geste en cours s'interrompt.
- Le terminal affiche chaque geste. Il compte les caractères écrits, sans les montrer.

### À savoir avant de prêter

- **Vos comptes sont ouverts.** Un clic dans votre messagerie est un clic de vous. L'agent a pour consigne de demander avant d'envoyer, d'acheter, de publier ou de supprimer, mais seule la carte vous protège : n'accordez « pour la session » qu'aux programmes que vous lui laisseriez.
- **Les images de votre écran partent au modèle**, chez son fournisseur, et restent dans la conversation le temps qu'elle les cite. Fermez ce qui ne doit pas être vu, ou utilisez `--only`.
- **Un éditeur de code contient souvent un terminal** : le prêter revient à prêter un terminal.
- Une seule conversation à la fois se sert de l'ordinateur (il est libre pour une autre 5 minutes après son dernier geste) ; les tâches planifiées et les sous-agents n'y ont pas accès.
- La page de neo est reconnue au titre de sa fenêtre. Pour plus de sûreté, répondez aux cartes depuis votre téléphone.

### Systèmes

| | |
|---|---|
| **Linux, session X11 (Xorg)** | pris en charge |
| **Linux, session Wayland** | refusé : Wayland ne laisse aucun programme voir ni piloter l'écran de cette façon. Choisissez une session « Xorg » à la connexion |
| **macOS** | expérimental. Autorisez votre terminal dans Réglages Système › Confidentialité et sécurité, aux rubriques *Enregistrement de l'écran* et *Accessibilité*, puis relancez-le. Seul l'écran principal est montré |
| **Windows** | non |

Ce qui est protégé, et ce qui ne l'est pas : [modèle de menace](contributing/security/threat-model-computer.md).
