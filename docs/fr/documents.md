# Interroger vos documents

Déposez des PDF ou des notes dans un projet, posez votre question : l'agent cherche dans les documents, répond, et cite la page. Un clic sur la citation ouvre le PDF à cette page.

![Une réponse tirée des documents du projet, chaque source en lien vers sa page](../assets/screenshots/web/chat-citations.png)

Rien ne part ailleurs pour la recherche : pas d'index à construire, pas de service à brancher. Seuls les passages trouvés sont donnés au modèle que vous avez choisi, comme pour tout fichier que l'agent lit.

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

La recherche se fait sur les **mots** : accents, majuscules, pluriels et terminaisons courantes du français et de l'anglais sont ignorés. Elle ne connaît pas les synonymes ; l'agent reformule quand un premier essai ne donne rien.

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
