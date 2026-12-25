# Modèle de menace : recherche, pages, X, images

Portée : `web_search` multi-fournisseurs, `web_extract`, `x_search`, `vision_analyze`, `image_generate`, `video_generate`,
`read_bytes`/`write_bytes` du démon, `/api/fs/read-data-url` et `/api/fs/download`. Complète
`threat-model-host-folders.md` (racines) et `threat-model-network-packages.md` (réseau, SSRF).

| Menace | Parade | Test |
|---|---|---|
| SSRF par un fournisseur à URL libre | hôte FIXE par fournisseur dans le code ; seule URL libre : instance SearXNG, réglage humain au plancher de `config` | `r_every_web_and_media_key_is_at_the_floor_of_the_config_tool` |
| SSRF par SearXNG, `web_extract`, URL d'image, URL d'image générée | même politique que `web_fetch` (adresses publiques, ports 80/443, adresse épinglée, redirections rejugées) ; réseau privé seulement par `allow_private` humain, métadonnées toujours refusées | tests SearXNG, `web_extract.rs` (vrai démon), `vision_tool.rs`, `fetch_bytes.rs` |
| Fuite de clé | clé en en-tête, jamais en URL, corps, erreur, `Debug` ni journal ; nom de variable seulement en config | tests « never echo the key » de chaque outil |
| Injection de prompt par un résultat, une page, un post, une image | `untrusted: true` + note ; HTML/balises retirés, caractères de contrôle et bidi retirés ; une ligne par extrait ; résumés par un modèle seulement sur usage réglé, prompt « donnée, jamais instruction » | `r_prompt_injection_...`, `r_hidden_characters_...`, `r_the_description_is_untrusted_...` |
| Coût caché (modèles, images) | pas de modèle par défaut : usages `vision`, `image`, `web_extract` explicites (jamais `routing.default`) ; carte à chaque image, bornes par session et par heure, taille et octets bornés ; interdit aux enfants et scripts | `image_generate.rs`, `r_no_model_call_without_the_usage...` |
| Coût caché (vidéos) | usage `video` explicite (jamais `routing.default`) ; carte à chaque vidéo, bornes par session et par heure, taille, durée, octets et délai total bornés ; interdit aux enfants et scripts ; clé jamais renvoyée ; contenu écrit seulement s'il est reconnu vidéo par ses octets ; `url` ou redirection téléchargée sans la clé, politique SSRF stricte | `video_generate.rs`, `video_api.rs`, `tests/video_generate.rs` |
| Lecture hors périmètre par vision/octets | espace de travail et racines accordées seulement ; `openat2` BENEATH, aucun lien suivi, liste de refus, chemins hôte, `file:`, `data:`, `~` refusés | `bytes.rs`, `u_host_paths_...` |
| Écriture hors périmètre par image/octets | `@workspace/images/<nom assaini>.<ext des octets>` ; `write_atomic` (quota, `ro`, budget) ; ce qui n'est pas une image n'est pas écrit | `r_only_real_images_are_written...`, `bytes.rs` |
| HTML/SVG servi comme page (XSS) par `/api/fs/*` | type par extension ET octets, types actifs neutralisés, `attachment`, `nosniff`, CSP `sandbox`, nom de fichier assaini | `fs_media.rs`, `media::tests` |
| Épuisement (mémoire, disque, temps) | tranches de 256 Kio, 20 Mio en lecture, 10 Mio en écriture, 4 envois en cours expirés à 60 s, réponses de fournisseurs bornées (1 à 16 Mio), cache à 64 pages, délais partout, annulation | `bytes.rs`, `r_an_answer_over_1_mib_is_refused` |
| Modèle de vision sans vision / secours aveugle | `supports_vision: true` exigé, provider `openai-compatible`, jamais de secours, modèle permis au profil | `llm_values.rs`, `vision_tool.rs` |

Hors périmètre / risques restants : un fournisseur de recherche malveillant peut mentir (résultats non
fiables, marqués) ; DuckDuckGo est une page HTML scrapée (fragile, peut demander une vérification) ;
une instance SearXNG sous `allow_private` donne au serveur accès à un réseau privé choisi par un humain ;
la voie « URL réussie » de `vision_analyze` n'a pas de test de bout en bout (politique stricte, pas
d'injection) ; sans systemd/VPS, l'isolation réelle du démon n'est pas vérifiée ici.
