# Artefacts

Les documents, pages et images que l'agent produit. Pour les modifier : [Studio](studio.md). [Toutes les pages sur l'interface](../web.md).

Quand l'agent produit un livrable autonome (un rapport en Markdown, une page HTML, une image SVG, un fichier de code, du texte), il l'écrit avec l'outil `artifact` au lieu de le noyer dans la réponse. Une carte apparaît dans le fil et l'artefact s'ouvre dans un volet à droite : *Aperçu* ou *Code*, liste des versions (les 50 dernières sont gardées), copie, téléchargement, *Modifier* (votre texte devient une nouvelle version, signée « vous »), renommage et suppression. Un document qui contient des tableaux, et un fichier CSV, se téléchargent aussi en classeur Excel (menu *⋯*), une feuille par tableau : il est fabriqué par le navigateur, sans modèle ; les nombres et les dates ISO (`2027-01-31`) sont de vrais nombres et de vraies dates, et rien n'est changé en formule. Pour reprendre les couleurs et la police de votre entreprise, l'administrateur dépose un classeur sous `templates/excel.xlsx` dans le dossier de données : les titres prennent sa première couleur d'accent et les cellules sa police de corps ; ses feuilles, formats et logo ne sont pas repris. Un document Markdown se télécharge aussi en fichier Word (titres, listes, tableaux, code, gras, italique ; un lien garde son adresse entre parenthèses, et une image seulement son texte), lui aussi fabriqué par le navigateur. Pour reprendre les styles de votre entreprise (polices, titres, couleurs), l'administrateur place un fichier Word à `templates/word.docx` dans le dossier de données ; ses en-têtes, pieds de page et logo ne sont pas repris. Il se télécharge aussi en présentation PowerPoint : chaque titre de premier ou de deuxième niveau, ou une ligne horizontale, ouvre une diapositive, les listes deviennent des puces, un tableau a sa diapositive, et une partie longue continue sur plusieurs ; gras, italique et liens restent en texte simple. Pour reprendre les couleurs et les polices de votre entreprise, l'administrateur dépose une présentation sous `templates/powerpoint.pptx` dans le dossier de données ; ses mises en page, fonds et logo ne sont pas repris. *Imprimer ou enregistrer en PDF*, dans le même menu, imprime le document seul, en noir sur blanc : choisissez *Enregistrer au format PDF* dans la fenêtre d'impression du navigateur.

Une page HTML tourne dans un cadre isolé : elle n'atteint ni l'application ni votre jeton, et tout accès réseau lui est coupé (ni script, ni police, ni image externes).

![Chat : l'artefact produit par l'agent s'ouvre dans un volet à droite](../../assets/screenshots/web/chat-artifact.png)

La page **Artefacts** les liste tous : recherche par titre, filtres par type, dossier et projet, lien vers la conversation d'origine. Un artefact survit à la suppression de sa conversation. En mode `enterprise` avec isolation, chacun ne voit que les siens (et ceux créés par le serveur).

![Artefacts : les livrables de l'agent en table, et une page HTML ouverte dans son cadre isolé](../../assets/screenshots/web/artifacts.png)

![Artefacts : la table et un document Markdown rendu, thème clair](../../assets/screenshots/web/artifacts-light.png)

- **Dossiers et projets** : un artefact peut aller dans un dossier (les vôtres, 200 au plus) et se rattacher à un projet. Celui que l'agent crée dans le dossier d'un projet y est rattaché d'office. Supprimer un dossier ne supprime pas ses artefacts : il les détache.
- **Plusieurs à la fois** : **Sélectionner**, ou un **appui long** sur une ligne (téléphone), puis *Déplacer…* ou *Supprimer* (200 au plus par action).
- **Infos** (menu « … ») : type, taille, nombre de versions et leur poids total, dates, auteur et note de la version, dossier, projet, identifiant.
- **Images et vidéos générées** (`image_generate`, `video_generate`) sont aussi des artefacts : l'artefact renvoie au fichier de l'espace de travail, il ne le copie pas.

![Artefacts : classés par dossiers et rattachés à des projets](../../assets/screenshots/web/artifacts-folders.png)

![Artefacts : une vidéo générée, lue dans son lecteur](../../assets/screenshots/web/artifacts-video.png)

![Artefacts : le volet « Infos » d'un artefact](../../assets/screenshots/web/artifacts-info.png)

![Artefacts sur téléphone : un appui long passe en sélection, la barre du bas déplace ou supprime](../../assets/screenshots/web/artifacts-select-mobile.png)

<details>
<summary>En détail : règles de l'outil <code>artifact</code>, adresses, API</summary>

- L'outil est offert aux sessions créées avec les outils (`tools.enabled`). Il n'écrit que dans la base du serveur, sans carte d'accord, et n'est jamais donné à un sous-agent.
- Une page HTML tourne dans un `iframe` sans `allow-same-origin`.
- **Images et vidéos** : le résultat de l'outil porte `artifact`, et le volet lit le fichier (`/workspace/<session>/videos/…`) avec votre jeton ; télécharger donne le fichier. Ces artefacts n'ont ni texte à modifier ni vue « Code ». L'outil `artifact` ne peut pas en créer, et le serveur refuse tout chemin hors de `/workspace/` ou contenant `..`. Si la publication échoue, le fichier reste dans l'espace de travail.
- **Dossiers** : 60 caractères par nom, un nom par dossier sans tenir compte de la casse. *Déplacer…* peut créer un dossier à la volée.
- **Adresses** : `?id=` pour un artefact, `?folder=` et `?project=` pour les filtres.
- **API** : `GET /api/artifacts?folder=<id|none>&project=<id|none>`, `GET|PATCH|DELETE /api/artifacts/{id}` (`title`, `folder_id`, `project_id`, `null` pour détacher), `GET /api/artifacts/{id}/versions`, `PUT /api/artifacts/{id}/content`, `POST /api/artifacts/bulk` (`{ids, action: "delete"|"move", folder_id?, project_id?}`, renvoie `{done, skipped}`), `GET|POST /api/artifact-folders`, `PATCH|DELETE /api/artifact-folders/{id}`.

</details>

## Artefacts vivants : des chiffres qui restent à jour

Demandez un tableau de bord « qui reste à jour » : l'agent fait une page HTML et dit à neo d'où viennent ses chiffres. À chaque ouverture de la page, neo interroge de nouveau ces sources et la page se redessine. Aucun modèle n'est appelé : cela ne coûte rien.

![Artefacts : une page vivante, dont neo tient les chiffres à jour](../../assets/screenshots/web/artifacts-live.png)

- **Les sources**, 6 au plus : une adresse `https` publique, un des [outils HTTP](../config/mcp.md#http_tools--outils-http-dun-profil-profilconfigyaml) de l'agent qui lit (`GET`), ou un script du dossier `cron-scripts` si votre serveur les permet. Une carte les montre toutes, et rien ne commence avant votre accord. Un script modifié depuis ne tourne plus : redemandez à l'agent.
- **Quand** : seulement pendant que quelqu'un regarde la page, toutes les 15 minutes sauf demande contraire (de 1 minute à 24 heures). **Actualiser** interroge tout de suite.
- **Si une source échoue**, la page garde ses derniers chiffres ; le « i » dit laquelle, et pourquoi.
- **Pour arrêter** : la croix du bandeau. La page reste, avec les chiffres écrits dedans.

La page elle-même n'a toujours aucun accès au réseau : neo lui donne les chiffres. API : `GET /api/artifacts/{id}/live` (`?fresh=1` pour redemander), `DELETE` pour arrêter.
