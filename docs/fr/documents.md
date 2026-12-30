# Interroger vos documents

Déposez des PDF ou des notes dans un projet, posez votre question : l'agent cherche dans les documents, répond, et cite la page. Un clic sur la citation ouvre le PDF à cette page.

![Une réponse tirée des documents du projet, chaque source en lien vers sa page](../assets/screenshots/web/chat-citations.png)

Par défaut, rien ne part ailleurs pour la recherche : pas d'index à construire, pas de service à brancher. Seuls les passages trouvés sont donnés au modèle que vous avez choisi, comme pour tout fichier que l'agent lit.

## Déposer des documents

1. Ouvrez **Projets** et choisissez votre projet. Pour un projet qui ne vit que dans neo, créez-le avec « Un dossier géré par Neo ».
2. Glissez vos fichiers dans la zone **Documents**, ou cliquez sur *Ajouter des documents*.
3. Commencez une conversation dans ce projet et posez votre question.

![Les documents déposés dans un projet](../assets/screenshots/web/project-documents.png)

Les fichiers vont dans le sous-dossier `documents` du projet. Vous pouvez aussi les y mettre autrement (page Fichiers, `git`, copie sur le serveur) : l'agent cherche dans **tout** le dossier de travail, pas seulement dans ce sous-dossier.

La zone Documents apparaît quand les [outils isolés](administration/isolated-tools.md) tournent et que neo peut ouvrir le dossier du projet : un dossier géré par neo, un espace partagé, ou un [dossier de la machine déclaré](administration/host-folders.md). Dans un dossier déclaré en lecture seule, l'ajout est refusé : déposez les fichiers sur la machine elle-même.

## Dans le terminal et dans l'éditeur

La même recherche marche avec `neo` et dans [votre éditeur](editors.md), sur le dossier où vous travaillez. Demandez simplement :

```
> Que disent mes documents sur le préavis ?
```

## Ce qui est lu

| | |
|---|---|
| **Formats** | PDF, Word (`.docx`), Excel (`.xlsx`), PowerPoint (`.pptx`), EPUB, CSV, notes (`.md`, `.markdown`, `.txt`, `.rst`, `.org`) |
| **Citation** | la page d'un PDF, la diapositive, la feuille ou le chapitre ; pour une note, le nom du fichier |
| **Taille d'un document** | 32 Mio, 3 000 pages, 8 Mio de texte ; par le navigateur, 10 Mio par fichier envoyé |
| **Nombre** | 1 000 documents par recherche ; au-delà, l'agent doit viser un sous-dossier |
| **Laissés de côté** | les dossiers cachés, `node_modules`, `target`, `vendor`, `dist` et les environnements Python |

La recherche se fait sur les **mots** : accents, majuscules, pluriels et terminaisons courantes du français et de l'anglais sont ignorés. Elle ne connaît pas les synonymes ; l'agent reformule quand un premier essai ne donne rien, et vous pouvez ajouter une [recherche par le sens](#recherche-par-le-sens).

## Recherche par le sens

Chercher « vacances » ne trouve pas une page sur les « congés annuels ». Avec cette option, éteinte par défaut, neo cherche **aussi** ce qui veut dire la même chose que la question. Les mots restent : les deux classements sont fusionnés, et un nom ou un nombre exact est toujours trouvé en premier. Les citations ne changent pas.

Il faut un **modèle d'embeddings**, qui transforme un texte en nombres comparables. Tout fournisseur qui a une adresse `/v1/embeddings` compatible OpenAI convient. Un administrateur l'allume.

### Tout sur votre machine, avec Ollama

1. Récupérez le modèle : `ollama pull bge-m3`.
2. Dans `config.yaml` :

   ```yaml
   providers:
     local:
       kind: openai-compatible
       base_url: http://127.0.0.1:11434/v1
       api_key_env: ""
   semantic:
     enabled: true
     provider: local
     model: bge-m3
   ```
3. Redémarrez neo. *Réglages › Système* montre l'index, et le met en pause. Réglez d'abord `provider` et `model` en laissant `enabled: false` : le même panneau dit où irait le texte et ce qui serait exclu, avant que rien ne parte.

![Réglages, Système : le modèle, ce qui est indexé, ce qui est exclu et le bouton de pause](../assets/screenshots/web/semantic.png)

### Avec un modèle sur une autre machine

**Tout le texte des documents cherchés est envoyé à cette machine**, et pas seulement les passages trouvés. neo vous demande de le confirmer : recopiez le nom de la machine dans `semantic.send_to`. Tant que ce n'est pas celui de l'adresse du fournisseur, rien ne part, et la recherche se fait par les mots. Cela vaut pour toute adresse autre que `localhost`, même dans votre propre réseau.

```yaml
semantic:
  enabled: true
  provider: mistral
  model: mistral-embed
  send_to: api.mistral.ai
  usd_per_million: 0.1      # pour les dépenses ; le prix du fournisseur
```

Les secrets que neo connaît sont masqués avant l'envoi.

### Ce qui ne doit pas partir

Un administrateur dit ce qui reste hors de l'index. **Ce qui est exclu n'est jamais envoyé au modèle**, sur cette machine ou une autre, et n'a pas de vecteur. Les mots le trouvent encore : ils se cherchent sur la machine de neo.

```yaml
semantic:
  local_only: true                                   # refuser tout modèle d'une autre machine
  exclude: ["*.csv", "rh/", "@juridique/contrats"]   # fichiers, dossiers, dossiers de la machine
  exclude_workspaces: ["compta"]                     # agents et espaces partagés
  exclude_marked: ["Confidentiel"]                   # documents qui portent cette mention
```

- **`local_only`** refuse tout modèle qui n'est pas sur `localhost`, même celui que nomme `send_to`. Sans modèle local qui réponde, la recherche se fait par les mots : neo ne se tourne jamais de lui-même vers un autre fournisseur.
- **`exclude`** nomme des fichiers et des dossiers à toute profondeur, sans tenir compte des majuscules ni des accents ; un dossier emporte tout ce qu'il contient. `*` s'arrête à un `/`, `**` non ; `@nom` est un [dossier de la machine](administration/host-folders.md) ; s'il est accessible sous deux noms, excluez les deux. Une règle qui ne pourrait jamais s'appliquer (`/srv/rh`, `!rh/ouvert.md`, une accolade non fermée) arrête neo au démarrage au lieu d'être ignorée.
- **`exclude_workspaces`** nomme des agents, pour leur propre dossier, et des espaces partagés. Les dossiers de la machine cherchés depuis là sont exclus de cette recherche aussi, mais pas de celles des autres : nommez-les dans `exclude`.
- **`exclude_marked`** lit le texte du document, sur la machine de neo, avant tout envoi. La mention compte partout dans ce que neo sait lire, même à l'intérieur d'un mot plus long. Une page scannée sans reconnaissance de caractères n'a pas de texte, donc pas de mention, mais rien n'en est envoyé non plus.

Quand tout ce qu'une recherche pourrait comparer est exclu par `exclude` ou `exclude_workspaces`, la question ne part pas non plus.

**Ce que cela ne fait pas.** Ces règles ne portent que sur la recherche par le sens. L'agent peut toujours lire un document exclu, et donne les passages qu'il trouve à son propre modèle : pour l'empêcher, retirez-lui le dossier. « Cette machine » est celle où mène l'adresse du modèle : une passerelle sur `localhost` qui transmet les textes à un service en ligne compte comme locale, et un modèle en ligne servi à travers Ollama aussi.

### Ce qui est gardé, et comment l'enlever

neo garde, dans sa base, une ligne par document : une empreinte de son emplacement et de sa version, le fournisseur et le nom du modèle, et pour chaque passage une empreinte et un vecteur. Ni le texte, ni le nom des fichiers. La liste des dossiers cherchés est gardée à côté.

| Ce qui arrive | Ce que deviennent les vecteurs |
|---|---|
| Le document change | les passages changés sont renvoyés ; les anciens s'en vont |
| Il est supprimé, déplacé ou renommé | ils s'en vont au passage suivant, dix minutes au plus ; à sa nouvelle place, il est réindexé |
| Il est désormais exclu | aucune recherche ne s'en sert après le redémarrage ; ils s'en vont au premier passage |
| `exclude_marked` change | chaque document est relu sur la machine de neo avant de servir ; ce qui reste n'est pas renvoyé |
| Il n'est plus exclu | il est indexé au passage suivant |
| Un autre modèle, ou un autre `document_prefix` | tous s'en vont, et l'index se refait |
| *Effacer l'index* dans *Réglages › Système* | tous s'en vont aussitôt, et l'index est mis en pause ; une fois repris, il se refait à partir des recherches suivantes |
| `enabled: false` | tous s'en vont au démarrage suivant |

Un dossier qui ne répond pas (un disque non monté) garde ses vecteurs jusqu'à son retour, 30 jours au plus après sa dernière recherche. Ce que garde le fournisseur d'un modèle distant dépend de ses conditions : neo ne peut pas l'effacer.

### Ce qui se passe ensuite

- **L'index se fait en arrière-plan**, dossier par dossier, à partir de la première recherche dans un dossier. Tant qu'un document n'y est pas, il est cherché par les mots, et le résultat le dit.
- **Il suit vos fichiers** : toutes les dix minutes, et à chaque recherche qui rencontre un document nouveau. Seuls les passages changés sont renvoyés. Un document supprimé quitte l'index au passage suivant. De même pour les documents auxquels seul un compte ou une conversation supprimés menaient, et pour les dossiers où personne n'a cherché depuis 30 jours.
- **Les droits d'abord** : une recherche ne compare que les documents que sa conversation peut lire.
- **Le modèle est arrêté, lent ou changé ?** Les mots répondent, et le résultat dit que le sens n'a pas servi. Changer de modèle refait l'index.
- **Chacun voit où vont ses documents** : la zone Documents d'un projet dit quelle machine reçoit le texte, combien de documents sont indexés et combien sont exclus. Une recherche dit combien elle en a exclu, sans les nommer.
- **Les dépenses** apparaissent avec les autres, sous le nom du modèle suivi de « (search by meaning) ». L'index s'arrête à `max_tokens_per_day` et reprend le lendemain.
- **Les sauvegardes** laissent l'index de côté, et le disent : neo le refait. Éteindre l'option l'efface au démarrage suivant.
- Les conversations et la mémoire se cherchent toujours par les mots, comme les documents dans un terminal ou un éditeur qui travaille sur votre propre machine.

Tous les réglages : [`semantic`](config/agents.md#semantic--recherche-par-le-sens).

### À quoi s'attendre

Mesuré sur la documentation de neo : 144 documents, 69 questions en français et en anglais. Le chiffre dit combien de fois le bon passage est parmi les 8 donnés à l'agent, par les mots seuls, puis avec le sens en plus.

| Questions | Par les mots | Avec `bge-m3` | Avec `e5-small` |
|---|---|---|---|
| Posées avec d'autres mots (34) | 53 % | 79 % | 65 % |
| Un nom exact (22) | 100 % | 100 % | 100 % |
| Un nombre (13) | 100 % | 100 % | 100 % |

Le choix du modèle compte. `e5-small` trouve davantage, mais met moins souvent le bon passage en première place que les mots seuls sur les questions posées avec d'autres mots (26 % contre 32 %) ; `bge-m3` le fait plus souvent (50 %).

Sur 1 000 documents courts (2 984 passages), avec 2 processeurs pour neo et le modèle ensemble :

| | `bge-m3` | `e5-small` |
|---|---|---|
| Faire l'index | 6 min 20 | 1 min 30 |
| Place dans la base | 4 Mio | 1,4 Mio |
| Mémoire de neo | 49 Mio, dont 6 en plus | 47 Mio, dont 3 en plus |
| Mémoire du modèle, dans son propre programme | 1,3 Gio | 0,7 Gio |
| Une recherche (par les mots seuls : 50 ms) | 180 ms | 130 ms |

Un serveur de 1 Gio de mémoire porte neo et son index, mais pas `bge-m3` à côté : faites tourner le modèle sur une autre machine. Les modèles étaient dans leur version 8 bits ; le vôtre peut être plus lent, et donner des résultats un peu différents. [Comment mesurer sur vos documents](https://github.com/NikkoAKstd/neo/blob/main/scripts/semantic/README.md).

## Les PDF scannés

Une page scannée est une image : neo la lit par reconnaissance de caractères (OCR), **sur la machine des outils, sans rien envoyer ailleurs**. L'image Docker a ce qu'il faut. Ailleurs, installez deux programmes ; aucun redémarrage n'est nécessaire :

| Système | Commande |
|---|---|
| Debian, Ubuntu | `sudo apt install tesseract-ocr tesseract-ocr-fra poppler-utils` |
| Fedora | `sudo dnf install tesseract tesseract-langpack-fra poppler-utils` |
| macOS | `brew install tesseract tesseract-lang poppler` |

- **Langues** : toutes celles de Tesseract installées sont utilisées, quatre au plus, français et anglais d'abord. Pour en ajouter une : `tesseract-ocr-deu`, `tesseract-ocr-spa`…
- **Durée** : quelques secondes par page, une page à la fois. Un long document se lit en arrière-plan ; l'agent dit quelles pages manquent, redemandez un instant après.
- **Limites** : les 200 premières pages scannées d'un document. L'écriture manuscrite n'est pas lue, et un mauvais scan donne des erreurs : vérifiez les noms et les chiffres sur la page.
- **Vérifier** : Réglages › Système › *Docteur* dit si les pages scannées sont lues, et ce qu'il manque.
- **Isolement** : les deux programmes tournent dans le démon d'outils, sans les variables du démon, avec un temps et une mémoire bornés, et sans réseau quand le système permet de le retirer.

## Si l'agent ne trouve pas

- **PDF scanné** : si l'agent répond « scanned images, without text », les programmes ci-dessus manquent, ou la page n'a rien de lisible.

- **Gros dossier, première question** : la lecture continue en arrière-plan. L'agent annonce combien de documents restent à lire ; redemandez un instant après. Les textes lus restent ensuite en mémoire tant que les fichiers ne changent pas.
- **PDF protégé ou abîmé** : il est nommé dans le résultat de l'outil, avec la raison.
- **La citation compte** : le lien vient de la recherche, pas du modèle, mais la phrase est du modèle. Ouvrez la page avant de vous y fier pour une décision.
