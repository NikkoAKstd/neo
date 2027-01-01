# Design

Système de la WebUI (`web/`). Mode **Operate** : un outil de travail, dense et lisible. Source de vérité : `web/src/app/globals.css` (jetons en tête de fichier). Contexte produit : `PRODUCT.md`.

## Principes (« Phosphore », Matrix en sobre)
- Un outil produit, pas un décor de film : surfaces nettes bordées d'un filet, titres gras et serrés, tables denses, relief discret sur ce qui se clique. Le thème tient dans la couleur, le signe et quelques instants de pluie.
- Un seul accent, le **vert phosphore** : `#3ddc84` en sombre, `#0f7a43` en clair (encre `#0b6b3a`). Actions principales, sélection, focus. Jamais de dégradé dans l'interface, jamais de texte en dégradé.
- **Le texte courant n'est jamais vert** (les liens, si). Il est gris clair neutre sur un noir teinté de vert (`#0c110e`), ou presque noir sur un papier froid (`#edf1ee`). Sombre par défaut ; système au choix. Couleurs en hexadécimal (contrastes vérifiés AA).
- La **pluie de signes** a trois places : la mascotte (à l'arrivée et pendant un tour), le mode Matrix, les chargements. Jamais derrière du texte à lire.
- « Réussi » (`--ok`) est un vert plus pâle que l'accent, toujours accompagné d'une icône ou d'un mot : la couleur seule ne distingue pas un état d'une sélection.
- L'état est lisible sans bruit : profil, projet, workspace, modèle, mode d'approbation.
- Les mots de l'interface courante (Chat, tâches, messages d'erreur) sont ceux de qui se sert de Neo, pas de qui l'installe (`PRODUCT.md`, Users).
- Aucun emoji ni glyphe comme icône : un seul jeu SVG (`web/src/components/Icon.tsx`, trait 1.75, 24×24).

## Identité visuelle
Tout est dessiné par `scripts/brand/build.mjs`, en cellules carrées comme des LED : on change le script, jamais les fichiers produits (`--check` le vérifie, dans `scripts/ci-local.sh`).
- **Le nom** s'écrit **neo**, en minuscules, dans le logo, la barre latérale et la documentation ; **Neo** en tête de phrase ou comme personnage dans l'interface.
- **Le signe** : un « n » dont le jambage droit tombe, comme une colonne de la pluie, sa tête plus claire. `docs/brand/signe-*.svg`, favicon et icônes d'app (`web/public/`), `<Mark>` dans la barre latérale.
- **Le logo** : `docs/brand/logo.svg` (lisible sur fond clair et sombre), `logo-dark.svg`, `logo-light.svg`.
- **La mascotte** : un petit écran de LED (11 × 9) dont le visage est l'état. `web/public/mascot/` (`<Mascot state>` dans `Icon.tsx`) : une averse d'une seconde puis un visage sur l'écran vide, la pluie pendant un tour, coche ou croix à la fin, points quand l'agent attend une réponse.
- **Oracle** a pour icône un cookie entamé, celui qu'elle offre dans sa cuisine.
Les animations respectent `prefers-reduced-motion`.

**Bannière du terminal** : le signe, une tuile carrée en pixels (grille 16×14, demi-blocs `▀▄█`, 7 lignes : une cellule est un peu plus de deux fois plus haute que large), à gauche du nom, son « n » sur les mêmes lignes que le mot, en police pixel (10 pixels de haut, traits de 2, 5 lignes, du vert clair au vert profond ; surtout des blocs pleins, aucun caractère de cadre). Mêmes grilles dans `crates/cli/src/ui.rs` (`MARK`, `LOGO`) et `web/src/lib/theme.ts` (`MARK`, `WORD`) : les modifier ensemble. La page web les dessine en SVG (`crispEdges`), pas en caractères, avec des pixels à la proportion d'un demi-bloc (8/7). Dégradation : 24 bits, 256 couleurs, 16 couleurs ; sans couleur (`NO_COLOR`) une silhouette en nuances ; en ASCII (`NEO_ASCII=1`) un petit dessin de lettres.

## Typographie
- Sans : **Inter** (variable, auto-hébergée, OFL). Code : **JetBrains Mono**, ligatures coupées.
- Échelle : 12 · 13 · 14 (base) · 15 (lecture) · 17 · 20 · 26. Titres en 700–800, `letter-spacing: -0.02em` à `-0.035em`, `text-wrap: balance`.
- Libellés de section (groupes du rail, en-têtes de table) : 10,5–11 px, 700, capitales, `letter-spacing: 0.06em`.
- Chiffres tabulaires pour les compteurs, durées et dates.

## Jetons (extrait)
| Rôle | Jeton | Sombre | Clair |
|---|---|---|---|
| Fond de contenu | `--bg` | `#0c110e` | `#edf1ee` |
| Volets (rail, listes, en-têtes de table) | `--panel` | `#080c0a` | `#e2e8e4` |
| Survol, sélection | `--panel-2` | `#1a231e` | `#d7dfda` |
| Surélevé (cartes, composer, menus, détail) | `--raised` | `#141b17` | `#ffffff` |
| Filets | `--line` `--line-strong` | `#26312b` · `#3b4a42` | `#c9d3cd` · `#abb8b0` |
| Relief des boutons | `--edge` | `#020403` | `#abb8b0` |
| Texte (courant · discret) | `--text` `--muted` | `#e4eae6` · `#9aa69f` | `#111a15` · `#54615a` |
| Accent (remplissage · encre · cadre) | `--accent` `--accent-ink` `--accent-deep` | `#3ddc84` · `#3ddc84` · `#1f8a50` | `#0f7a43` · `#0b6b3a` · `#07492a` |
| États | `--danger` `--ok` `--warn` `--info` (+ `-soft`) | teintes claires | teintes foncées (AA) |

Rayons : 4 · 6 · 8 · 10. Espacement : grille de 4. Ombres seulement pour menus et composer ; le relief des boutons est un trait plein (`box-shadow: 0 2px 0 var(--edge)`), pas un flou.

## Composants
- **Boutons** (relief) : une face posée sur un cadre de 2 px (`--edge`, `--accent-deep` pour le principal) ; au survol la face monte d'un pixel, au clic elle s'enfonce. `.btn` (défaut), `.btn.primary` (accent, une seule action principale par vue), `.btn.ghost` (plat), `.btn.danger`, `.btn.sm`, `.icon-btn` (plat). `prefers-reduced-motion` fige le relief.
- **Contrôle segmenté** (`.seg`) : un groupe bordé ; le choix (`aria-checked`, `aria-pressed` ou `aria-selected`) est une face en relief.
- **Tables** (`.table-card` + `.data-table`) : en-têtes en capitales sur `--panel`, lignes de 44 px, survol léger, ligne choisie sur `--accent-soft` avec un trait d'accent à gauche, nombres tabulaires alignés à droite.
- **En-tête de page** (`.page-head`, `.scene-head`) : un seul `<h1>` par écran, 26 px en 800 (22 px sur téléphone). À quoi sert l'écran se lit dans le bouton « i » à côté du titre, pas dans un paragraphe dessous. Pas de fil d'Ariane sur un écran de premier niveau. Sur téléphone, la liste des projets ou des salons porte son titre (`.side-title`).
- **Explication à la demande** (`web/src/components/Info.tsx`) : l'interface n'est pas une documentation. Un écran montre un titre, un état et une action ; le pourquoi et le comment vont derrière un bouton « i » (`<Info about={titre}>…</Info>`), ou un court libellé souligné (`text`) quand l'explication est la suite naturelle d'un refus. La bulle prend le focus, Échap la ferme sans fermer la fenêtre dessous. Le bouton se pose hors du `<label>`, qui l'activerait.
  - Reste visible, en une phrase courte : une perte de données, un coût, un accès accordé.
  - Un texte d'interface affiché d'office ne dépasse pas 80 caractères : `scripts/screenshots/audit.mjs` le vérifie. Ce que l'agent ou la personne a écrit se marque `data-content`.
- **Étiquettes** (`.tag`, `.badge`) : rectangles à rayon 4, filet, 11,5 px en 600.
- **Champs** : `.input`, `select.input` (chevron dessiné), focus = bordure d'accent + anneau doux.
- **Menu** (`web/src/components/Menu.tsx`) : actions d'une ligne ou d'un écran ; portail en position fixe, Échap, flèches, focus rendu.
- **Liste de conversations** : groupes par récence, actions dans un menu, renommage en place, squelettes de chargement, états vides rédigés.
- **Blocs de code** : en-tête avec le langage (nom propre) et bouton Copier ; coloration highlight.js (`web/src/lib/highlight.ts`, langages choisis, jetons `--hl-*` AA en sombre et clair) ; langage inconnu ou absent = texte brut, sans deviner ; ligatures coupées.
- **Documents** (`web/src/components/Doc.tsx`) : tout contenu Markdown (mémoire, âme du profil, skills, résultats de tâches, fichiers `.md`) s'affiche rendu ; un bouton **Modifier** passe en mode code et **Aperçu** revient. Les autres fichiers s'affichent en code coloré d'après l'extension. Pas de `<pre>` brut pour du Markdown.
- **Actions de ligne** : une ou deux actions fréquentes en boutons, le reste dans un `Menu` (« … ») ; les actions destructrices y sont en rouge, séparées.
- **Pastilles du rail** : au bout de la ligne quand le menu est déplié, sur l'icône quand il est replié ou sur téléphone. L'état du serveur ne montre un texte (« à voir », « en échec ») que s'il y a quelque chose à voir.
- **Graphique par jour** (`DayBars.tsx`, `lib/daily.ts`) : toute la période s'affiche, jours vides compris ; barres par semaine au-delà de 92 jours ; huit dates au plus sous l'axe.
- **Accords** : une clé de traduction écrit « {0} élément(s) » ; `tr` accorde le pluriel sur le nombre qui précède. Ne jamais coller un nombre devant un `tr("élément(s)")`.
- **Dashboard** : un widget d'une colonne sans voisin remplit sa rangée (`aloneOnRow`).
- **Cases, boutons radio, glissières** : natifs, teintés par `accent-color`.
- **Fichier** (`FilePick.tsx`) : un bouton et le nom choisi, jamais le champ natif visible (il parle la langue du navigateur).
- **Onglet long des Réglages** (`SectionNav.tsx`) : une rangée de liens vers les sections, à partir de cinq.
- **Composer** : une carte surélevée ; options (modèle, effort, mode, workspace) en texte discret sous le champ ; envoi en bouton rond.
- **Navigation** : rail à gauche (icône + libellé, groupes en petites capitales, l'entrée active est une face surélevée marquée d'un trait d'accent qui glisse), barre en bas sur téléphone.
- **Artefacts** (`web/src/components/Artifacts.tsx`) : carte dans le fil (pastille de type colorée, titre, « Ouvrir »), volet à droite du chat (agrandissable), page `/artifacts/` en table + détail. Le détail : Aperçu / Code, sélecteur de version, copier, télécharger, modifier (nouvelle version), renommer, supprimer. HTML et SVG dans un `iframe` `sandbox="allow-scripts"` (sans `allow-same-origin`) avec une CSP sans réseau posée avant tout le contenu (`sandboxDoc`). Teinte par type : HTML `--info`, SVG `--ok`, code `--hl-keyword`, Markdown accent.

- **Mode Code** (`CodeStart.tsx`, `CodeBar.tsx`, `CodeDialogs.tsx`) : le chat, sans rien autour. Trois champs au-dessus du composer (environnement, dépôt, branche ; la branche a toujours le sien), puis, une fois lancé, une barre posée sur le composer dont elle partage le bord : où l'on est, ce qui a changé, pousser, ouvrir la PR. Les réglages d'un environnement sont des lignes nom / valeur avec « + » et « − », jamais une zone de texte. Deux forges, un seul écran : la forge n'est nommée que là où elle change quelque chose (une liste qui mêle les deux, le compte, « MR » au lieu de « PR »).

## Mouvement
150–250 ms, uniquement pour un changement d'état (survol, ouverture d'un menu ou d'un panneau, chargement). `prefers-reduced-motion` coupe tout. Un seul moment écrit : la **jauge d'effort**.
- **Jauge d'effort** (`EffortGauge.tsx`, `EffortFx.tsx`, `lib/effortFx.ts`) : un cran par niveau du modèle (`effort_levels`, donné par le serveur), jamais un niveau qu'il n'a pas ; chaque niveau dit ce qu'il change. La barre est un canevas animé dont la vitesse et la densité suivent l'effort ; un changement accélère ou ralentit sans couper. Six scènes dans Réglages › Apparence : pixels (défaut, un panneau de LED), particules, chevrons, montagnes, neurones, synthwave. Des plans qui défilent à des vitesses différentes (parallaxe), des teintes moyennes posées sur le fond du thème ; ni blanc pur, ni halo, ni clignotement. C'est la seule exception à l'accent unique et à l'interdiction des dégradés : chaque scène a ses trois couleurs, modifiables, et reste enfermée dans la barre (et dans les vignettes des réglages) ; le texte garde les couleurs du thème. « Automatique » est un interrupteur qui nomme le niveau médian. Clavier : flèches, Début, Fin, Échap ; le niveau ne part qu'au relâchement. Mouvement réduit : une image fixe, dont la densité dit encore le niveau.
- **Mode Matrix** (`FanOut.tsx`, `lib/fanOut.ts`) : une pluie de signes inventés, en LED, dans des verts moyens. Trois usages, chacun avec un sens : derrière l'interrupteur (il pleut quand le mode est actif), une averse unique d'1,7 s qui part de la pastille du modèle à l'activation, et dans le panneau d'une dispersion un signe par agent (mouvant : au travail ; fixe : terminé ; croix : manqué), doublé d'un texte et d'une liste lisibles. Jamais de pluie derrière du texte à lire, ni en boucle dans la conversation. Mouvement réduit : ni averse ni défilement.
- **Terminal** (`crates/cli/src/fx.rs`, `dial.rs`, `fan.rs`) : les mêmes scènes, Pixels et la pluie, couleurs par défaut, réduites aux moyens du terminal ; rien ne bouge sans couleurs.
- **Continuité** : fondu entre les modes (opacité seule), pastille du rail qui glisse vers le mode actif, messages qui arrivent dans une conversation ouverte (jamais un historique chargé d'un bloc).
- **Retour d'état** : envoi ⇄ arrêt dans le même bouton (la flèche s'efface, le carré arrive), trait d'activité en haut du composer pendant un tour, mascotte de l'écran vide qui réagit au clic.

## Modèles (Réglages)
Fiche d'un modèle : fenêtre de contexte (jauge logarithmique 4 k → 2 M), prix d'entrée et de sortie, coût d'un tour type (20 k en entrée, 2 k en sortie), pastilles de capacités (Vision, Outils, Raisonnement, Rapide), niveaux d'effort acceptés. Un champ que le provider ne publie pas reste « — », jamais deviné. L'ajout passe par le catalogue du provider (filtre par usage, capacité, tri par prix ou contexte) puis une fiche à valider ; le serveur écrit `config.yaml` et demande un redémarrage.

## Outillage de design
Le skill **Impeccable** (Apache 2.0, dépôt pbakaus/impeccable) est versionné dans `.claude/skills/impeccable/` : `PRODUCT.md` et ce fichier sont son contexte. Dans une session Claude Code du repo : `/impeccable critique|audit|polish|animate <cible>`. Le lanceur `.claude/skills/impeccable/scripts/impeccable` télécharge un binaire à la première exécution : à lancer sciemment, ou lire `PRODUCT.md` et `DESIGN.md` directement.

## Accessibilité
Cible WCAG AA : contraste, focus visible (`:focus-visible`), navigation clavier complète, noms accessibles sur toutes les icônes.
- **Cibles** : 24 px au minimum au pointeur fin (la zone cliquable peut déborder de l'icône), 40 px (`.btn`, `.search`) puis 44 px sur téléphone (`pointer: coarse` et ≤ 760 px). Les règles tactiles se placent **après** le squelette de l'interface (fin de `globals.css`) : une règle de base écrite plus bas les annule.
