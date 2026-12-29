# Conversation vocale

[Toutes les pages sur l'interface](../web.md).

Quand le champ de saisie est vide, le bouton d'envoi devient **Conversation vocale** (des barres de son). Touchez-le : vous parlez, votre phrase part après un court silence, la réponse est lue à voix haute pendant qu'elle s'écrit, puis Neo vous écoute de nouveau.

![Conversation vocale, sur téléphone](../../assets/screenshots/web/voice-mobile.png)

- **Couper la parole** : touchez le cercle ; la réponse s'arrête et Neo vous écoute. Pendant que vous parlez, le toucher envoie tout de suite.
- **Une autorisation se donne à l'écran**, jamais à la voix. Neo dit qu'il attend, et la carte est au-dessus du cercle.
- Le code, les tableaux et les adresses ne sont pas lus. Une réponse longue s'arrête après une minute et demie environ : la suite est à l'écran.
- Le micro se ferme quand vous quittez, ou après trois minutes sans un mot. L'écran reste allumé pendant la conversation.

**Ce qu'il faut** : un micro et une page en HTTPS (ou `localhost`), et un modèle de transcription dans [`routing.voice`](../config.md). La voix est celle du modèle de `routing.speech` ; sans lui, celle de votre navigateur.

**Où va le son** : la détection de la parole se fait dans le navigateur. Seules les phrases dites partent, à votre serveur, qui les envoie au modèle de transcription ; rien n'est gardé.

**Voix clonées** (Réglages → Modèles, carte Voix) : enregistrez votre voix ou déposez un fichier (3 minutes au plus), cochez le consentement, puis demandez à l'agent un fichier audio « avec ma voix ». Il faut un provider OpenRouter avec sa clé ; l'extrait reste dans `<data_dir>/voices/` et part chez OpenRouter à chaque génération. Une voix n'est visible que de son créateur.

![Réglages : voix clonées](../../assets/screenshots/web/settings-voices.png)

L'outil `text_to_speech` reçoit `voice: "mine"` (la plus récente) ou le nom d'une voix, et la carte d'approbation le montre. La lecture à voix haute des réponses garde la voix ordinaire. API : `GET|POST /api/voices`, `DELETE /api/voices/{id}`, `POST /api/voices/{id}/test`.
