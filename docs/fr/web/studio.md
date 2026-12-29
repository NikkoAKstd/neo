# Studio : modifier ce que l'agent a produit

[Toutes les pages sur l'interface](../web.md).

L'onglet **Studio** d'un artefact ouvre un éditeur adapté à son type. Tout est enregistré automatiquement en tant que version « vous » ; les enregistrements à moins de 10 minutes d'écart sont fusionnés en une seule. Si l'agent écrit une version pendant que vous modifiez, le Studio le dit et propose de garder la vôtre ou de charger la sienne.

| Artefact | Éditeur | À installer ? |
|---|---|---|
| Document, texte, code | champ de texte avec barre de mise en forme et aperçu en direct | non |
| Image | recadrer, pivoter, ajuster, filtres, dessin, formes, texte, taille, retouche IA | non |
| Vidéo | découper, capturer une image ; avec ffmpeg : vitesse, volume, filtres, GIF, MP3 | ffmpeg pour le reste |
| Diagramme (`diagram`) | draw.io | oui |
| Diagramme Mermaid (`mermaid`) | source et rendu en direct | oui |
| Dessin Excalidraw (`excalidraw`) | Excalidraw | oui |

Un administrateur installe les éditeurs d'un clic, dans Réglages › Système › Studio (ou `neo studio install …`). Ils viennent des publications officielles, leurs empreintes sont épinglées et vérifiées avant l'extraction, puis le serveur les sert lui-même, dans un cadre isolé sans sortie.

![Studio : un diagramme ouvert dans draw.io](../../assets/screenshots/web/studio-diagram.png)

![Studio sur téléphone](../../assets/screenshots/web/studio-diagram-mobile.png)

![Studio : un diagramme Mermaid, source et rendu en direct](../../assets/screenshots/web/studio-mermaid.png)

![Studio sur téléphone : Excalidraw](../../assets/screenshots/web/studio-excalidraw-mobile.png)

![Studio : un document Markdown corrigé à la main, avec l'aperçu en direct](../../assets/screenshots/web/studio-markdown.png)

![Studio sur téléphone : l'éditeur Markdown](../../assets/screenshots/web/studio-markdown-mobile.png)

<details>
<summary>En détail : enregistrement, diagrammes et documents</summary>

- Quitter, changer d'onglet ou de document enregistre d'abord ce qui attend ; si l'enregistrement échoue, il est réessayé et l'on vous demande avant d'abandonner. Un conflit de version répond HTTP 409. Les 50 dernières versions sont gardées.
- **draw.io** : le contenu est le XML `mxfile`, que l'agent écrit avec l'outil `artifact`. L'éditeur tourne dans une iframe `sandbox="allow-scripts"`, sans accès au jeton ni à la page. L'onglet **Aperçu** montre l'image PNG du dernier enregistrement ; export `.drawio` (Télécharger). Sur téléphone : plein écran (Échap pour sortir) et barre d'outils compacte (`ui=min`). La liste des artefacts s'efface pour laisser la largeur au dessin.
- **Mermaid** : rendu à côté du source (au-dessus sur téléphone), avec `securityLevel: strict` ; le SVG ne quitte pas le cadre. Une erreur de syntaxe s'affiche sous le champ sans effacer le dernier dessin valide. Sans l'éditeur installé, le diagramme se lit en source ; export `.mmd`.
- **Excalidraw** : le contenu est la scène JSON, avec un aperçu PNG comme draw.io ; export `.excalidraw`.
- Mermaid et Excalidraw viennent des paquets npm officiels (`registry.npmjs.org`, empreintes SHA-512).
- **Documents** : champ de texte natif (sélection, correcteur et dictée du téléphone fonctionnent). Pour le Markdown, barre de mise en forme (gras, italique, titres, listes, citation, code, lien) et **Écrire** / **Aperçu** / **Les deux** sur grand écran.

</details>

**Images.** L'original n'est jamais modifié : *Enregistrer* écrit un nouveau fichier à côté et une nouvelle version de l'artefact. Un filtre remplace le précédent, *Défaire* / *Refaire* reviennent sur chaque étape, *Original* annule tout.

![Studio sur téléphone : retoucher une image](../../assets/screenshots/web/studio-image-mobile.png)

<details>
<summary>En détail : les outils de l'éditeur d'image</summary>

- **Recadrer** : un cadre à déplacer, à redimensionner par les coins ou à retracer. **Pivoter** : quarts de tour, retournements, inclinaison de −45° à 45°, recadrée sans coin vide ou avec l'image entière.
- **Ajuster** : luminosité, contraste, saturation. **Filtres** en vignettes, avec leur intensité : noir et blanc, sépia, vintage, négatif, flou, netteté, vignette ; « Aucun » retire le filtre. Ils portent sur l'image, pas sur les dessins ni les textes.
- **Dessiner**, **Formes** (flèche, ligne, rectangle, ellipse), **Texte** (à glisser, corriger, recolorer ou retirer) et **Taille** (100, 75, 50, 25 %, dimensions affichées).
- Raccourcis : `Ctrl+Z`, `Ctrl+Maj+Z`. *Original* se défait aussi ; si l'image a déjà été enregistrée, il repart de la plus ancienne version gardée.
- Tout se passe dans un canvas du navigateur : côté le plus grand ramené à 4096 px, aperçu à 1600 px. Le fichier écrit s'appelle `nom-edit-….png` (JPEG pour une photo JPEG) ; sa version n'est jamais fusionnée avec la précédente.
- Sur téléphone, les outils sont en bas de l'écran, l'image au-dessus.

</details>

**Retouche IA** (visible quand `routing.image` désigne un modèle utilisable) : décrivez le changement (« remplace le ciel par un coucher de soleil »), éventuellement après avoir **entouré** ou **peint** la zone ; seule cette zone est alors remplacée, le reste garde sa pleine résolution. C'est **payant** : `media.image.max_per_hour` borne le nombre de retouches par heure pour tout le serveur.

![Studio sur téléphone : retouche IA d'une image, zone entourée au doigt](../../assets/screenshots/web/studio-image-ai-mobile.png)

<details>
<summary>En détail : protocole et limites de la retouche IA</summary>

- Le serveur envoie l'image, réduite à 1536 px au plus, au modèle de l'usage `image`. Le résultat se pose sur l'image : *Défaire* le retire, *Enregistrer* le garde.
- `media.image.edit_api` choisit le protocole : `images` (`POST /images/edits`, multipart avec masque transparent : OpenAI `gpt-image-*` et `dall-e`), `chat` (`POST /chat/completions` avec `modalities: [image, text]`, la zone teintée en rouge : OpenRouter, Gemini « Nano Banana »), ou `auto` (`images` pour les modèles d'OpenAI, `chat` pour les autres).
- Au-delà de la limite horaire : HTTP 429. Réponse bornée par `media.image.max_bytes`, délai `media.image.timeout_s`. Le coût rapporté par le fournisseur est inscrit à la session de l'artefact.
- Il faut le droit de modifier l'artefact : `POST /api/artifacts/{id}/ai-edit` (JSON `prompt`, `image`, `mask`?, `marked`? en PNG base64). Rien n'est écrit côté serveur.

</details>

**Services d'image auto-hébergés** (bouton « Services », 6 au plus, déclarés par l'administrateur dans `media.studio.services`) : détourer le fond avec `rembg s`, agrandir avec un serveur Real-ESRGAN, etc. L'adresse vient uniquement de la configuration, jamais de la requête ni de l'agent.

<details>
<summary>En détail : déclarer un service d'image</summary>

- Champs : `id`, `label`, `url` (`http(s)://`, sans identifiants), `protocol` (`multipart` : le fichier dans un champ de formulaire ; `raw` : l'image en corps de requête), `field`, `timeout_s` (10 à 600). Exemple pour `rembg s` : `url: http://127.0.0.1:7000/api/remove`, protocole `multipart`, champ `file`.
- Aucune redirection suivie, aucune clé envoyée (service local ou réseau de confiance) ; l'erreur du service n'est pas recopiée.
- La réponse doit être une image, jugée sur ses octets, d'au plus `media.studio.max_mb` (64 Mo au maximum). Elle se pose comme une retouche.
- `POST /api/artifacts/{id}/image-service` ; `GET /api/studio` ne liste que les `id` et libellés.

</details>

**Vidéos.** Les réglages s'appliquent aussitôt au lecteur, et rien n'est calculé avant *Enregistrer* ; un filtre remplace le précédent et la durée du résultat est affichée.

- **Sans ffmpeg** : découper (en temps réel, indisponible sur Safari) et capturer l'image affichée.
- **Avec ffmpeg** (Réglages › Système › Studio, ou `neo studio install ffmpeg`), le montage se fait **dans le navigateur**, Safari compris : découpe sans réencodage ou à l'image près, vitesse (×0,25 à ×4), volume ou son coupé, filtres, hauteur (1080 à 360 p), taille visée, export GIF et extraction du son en MP3.
- Un réencodage prend plusieurs fois la durée de l'extrait ; au-delà de 400 Mo, la vidéo n'est pas montée dans le navigateur. Un fichier fait 200 Mo au plus (`media.studio.max_mb`, 1 à 1024).

![Studio sur téléphone : monter une vidéo](../../assets/screenshots/web/studio-video-mobile.png)

<details>
<summary>En détail : découpe, formats, ffmpeg et transferts</summary>

- **Découper** : « Début ici » et « Fin ici » à la position du lecteur, puis **Lire l'extrait**. Sans réencodage, la découpe est instantanée mais calée sur l'image clé précédente : l'extrait peut commencer quelques secondes plus tôt.
- La netteté, la vignette et un volume au-delà de 100 % ne se constatent qu'une fois enregistrés.
- **Capturer l'image** prend le filtre et écrit un PNG à côté de la vidéo, à télécharger aussi. Sans ffmpeg, la découpe passe par `MediaRecorder` (WebM réencodé, le temps de l'extrait).
- **Export GIF** : 480 px, 12 images/s, 60 s au plus, enregistré à côté de la vidéo. Le MP3 est téléchargé. Le format reste celui de l'original (mp4 : H.264 et AAC ; webm : VP8 et Opus).
- **ffmpeg** : paquet npm officiel `@ffmpeg/core` 0.12.10, environ 21 Mo, SHA-512 épinglé, servi sous `/studio/ffmpeg/`. Il tourne en WebAssembly, sur un seul fil, dans une iframe isolée (`sandbox="allow-scripts"`, CSP `connect-src 'self'` : rien ne sort).
- **Transferts** : l'envoi (`POST /api/fs/upload-media`, `Content-Length` obligatoire, extensions png, jpg, webp, gif, webm, mp4, espace de travail d'une session seulement) et la lecture (`GET /api/fs/download`) se font en flux, par tranches de 256 Ko. Le démon tient en mémoire un seul gros envoi à la fois ; le navigateur, lui, charge le fichier en entier (lourd sur téléphone au-delà de quelques dizaines de Mo).
- Seul le Studio peut rediriger un artefact média, et toujours vers un fichier de la même session : l'agent ne le peut pas.

</details>

**Qui peut modifier.** Hors mode entreprise, toute personne qui voit l'artefact, sauf un lecteur. En mode entreprise, seuls le propriétaire et les administrateurs, sauf si le propriétaire a choisi **Autoriser tous à modifier** dans le menu de l'artefact (réglage `editable_by`, `owner` ou `anyone`) ; un lecteur ne modifie jamais. Sans droit d'écriture, l'onglet Studio n'apparaît pas et l'API répond 403. Ce réglage ne change que l'écriture : le partage en lecture entre comptes n'existe pas.
