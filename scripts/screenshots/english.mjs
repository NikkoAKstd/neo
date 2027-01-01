// Les captures en anglais (README.md, accueil du site) : la même démonstration, l'interface en anglais. L'interface se
// traduit elle-même (langue du navigateur) ; les données de démonstration (seed.mjs, mock-llm.mjs) sont en français, et
// c'est cette table qui les traduit dans la page, juste avant la photo. Un texte français oublié est signalé.

import { readFile } from "node:fs/promises";

const DEMO = {
  "Aucune donnée de client dans une conversation. Règles : ": "No client data in a conversation. Rules: ",
  "Confidentiel": "Confidential",
  "site-vitrine": "showcase-site",
  "comptabilite": "accounting",
  "approfondi: answers": "deep: answers",
  "rapide: answers": "fast: answers",
  "feature/recherche": "feature/search",
  "recherche.md": "search.md",
  "ventes.csv": "sales.csv",
  "atelier/": "studio/",
  "/projets/": "/projects/",
  "exemple.fr": "example.com",
  "exemple.com": "example.com",
  "exemple.org": "example.org",
  // sous-agents
  "Un test échoue de façon intermittente, une idée ?": "A test fails now and then, any idea?",
  "Trouver pourquoi le test du verrou échoue une fois sur vingt": "Find why the lock test fails one time in twenty",
  "Je lis le test, puis je le relance en boucle pour voir l'échec.": "I read the test, then run it in a loop to see the failure.",
  "Deux fils passent ensemble : la lecture et l'écriture du drapeau sont séparées.": "Two threads get through together: the flag is read and written in two steps.",
  // conversations
  "Peux-tu résumer l'architecture du dépôt ?": "Can you sum up this repository's architecture?",
  "Voici la ": "Here is the ",
  "carte du dépôt": "map of the repository",
  ", du plus bas niveau au plus haut :": ", from the lowest level to the highest:",
  "Rôle": "Role",
  "base SQLite, sessions, projets, réglages": "SQLite database, sessions, projects, settings",
  "boucle d'agent, routage des modèles, compression": "agent loop, model routing, compression",
  "outils exécutés par le démon isolé": "tools run by the isolated daemon",
  "WebSocket JSON-RPC, REST, interface web": "JSON-RPC over WebSocket, REST, web interface",
  "le REPL ": "the ",
  ", sans serveur": " REPL, without a server",
  "Le serveur et la CLI ": "The server and the CLI ",
  "partagent le même noyau": "share the same core",
  " : aucune logique d'agent n'est dupliquée.": ": no agent logic is written twice.",
  "Souhaitez-vous le détail d'une crate en particulier ?": "Would you like the details of one crate?",
  "Architecture du dépôt": "Repository architecture",
  "Test instable (verrou)": "Flaky test (lock)",
  "Veille des dépendances": "Dependency watch",
  "Éditeur de code": "Code editor",
  "Script du matin": "Morning script",
  "Premiers pas": "First steps",
  "Page d'accueil": "Home page",
  "Feuille de route CLI": "CLI roadmap",
  "Newsletter de décembre": "December newsletter",
  "Article 3 du blog": "Blog post 3",
  "site-vitrine": "showcase-site",
  // salons, espaces
  "Équipe": "Team",
  "equipe": "team",
  "@veille": "@watch",
  "veille": "watch",
  "@coder peux-tu relire le test qui échoue ?": "@coder can you look at the failing test?",
  "J'ai relu le test qui échoue. La cause la plus probable est une ": "I read the failing test. The most likely cause is a ",
  "course": "race",
  " entre deux tâches :": " between two tasks:",
  "la première écrit le fichier de verrou ;": "the first one writes the lock file;",
  "la seconde le lit avant la fin de l'écriture.": "the second one reads it before the write is over.",
  "Correctif minimal : écrire dans un fichier temporaire puis renommer (le renommage est atomique).": "Smallest fix: write to a temporary file, then rename it (renaming is atomic).",
  // tâches
  "Relire la PR sur le verrou": "Review the lock PR",
  "Répondre aux retours de la CI": "Answer the CI failures",
  "Rédiger le guide de déploiement": "Write the deployment guide",
  "Planifier la mise à jour mensuelle": "Plan the monthly update",
  "Écrire la page d'accueil": "Write the home page",
  "Mettre à jour les dépendances": "Update the dependencies",
  "Corriger le test instable": "Fix the flaky test",
  "Publier la version 0.22": "Release version 0.22",
  "#revue": "#review",
  "revue": "review",
  "Bonjour, que sais-tu faire ?": "Hello, what can you do?",
  "Rapport hebdomadaire": "Weekly report",
  "Sauvegarde de la base": "Database backup",
  "Alerte de production": "Production alert",
  "Résume les nouveautés des dépendances Rust suivies et signale les failles.": "Sum up what is new in the Rust dependencies we follow, and report vulnerabilities.",
  "Prépare le rapport de la semaine : sessions, tâches terminées, points ouverts.": "Prepare the week's report: sessions, finished tasks, open points.",
  "Rappelle de vérifier la dernière sauvegarde de neo.db.": "Remind me to check the last backup of neo.db.",
  "Voici une alerte. Cherche la cause dans les journaux et résume-la en cinq lignes.": "Here is an alert. Find the cause in the logs and sum it up in five lines.",
  // Oracle
  "Écris l'article 3 du blog et prépare la newsletter de décembre.": "Write blog post 3 and prepare the December newsletter.",
  "C'est lancé :": "Both are under way:",
  ", dans ": ", in ",
  " ;": ";",
  ", nouvelle session.": ", in a new session.",
  "Je vous rapporte leurs réponses dès qu'elles arrivent.": "I will bring you their answers as they come in.",
  "L'": "",
  "article 3": "Post 3",
  " est rédigé : 820 mots dans ": " is written: 820 words in ",
  ". Il reste à choisir l'image d'en-tête ; je vous en propose trois ?": ". The header image is still to be chosen: shall I suggest three?",
  " · a répondu": " · answered",
  "La ": "The ",
  "newsletter de décembre": "December newsletter",
  " est prête dans ": " is ready in ",
  "newsletter/decembre.md": "newsletter/december.md",
  ". Je ne l'envoie pas sans votre accord : je l'envoie demain à 9 h ?": ". I will not send it without your approval: shall I send it tomorrow at 9?",
  "Newsletter rédigée dans newsletter/decembre.md : trois nouveautés (Oracle, vues Semaine et Calendrier, reprise économe) et un mot de fin.": "Newsletter written in newsletter/december.md: three new features (Oracle, Week and Calendar views, cheaper resume) and a closing word.",
  "Brouillon écrit dans drafts/article-3.md (820 mots) : introduction, trois étapes de migration, encadré sur les sauvegardes.": "Draft written in drafts/article-3.md (820 words): introduction, three migration steps, a box about backups.",
  "Compte rendu : prête": "Report: ready",
  "Compte rendu : article rédigé ; res": "Report: post written; the",
  // mode Code
  "Limite des essais de connexion": "Limit sign-in attempts",
  "La connexion refuse maintenant la sixième tentative d'une même adresse en une minute, avec une réponse ": "Sign-in now refuses the sixth attempt from the same address within a minute, with a ",
  "429": "429 response",
  " compte les essais récents.": " counts recent attempts.",
  " l'appelle avant de vérifier le code.": " calls it before checking the code.",
  "Le commit est prêt ; je peux ouvrir la PR si vous le souhaitez.": "The commit is ready; I can open the PR if you like.",
  "boutique": "shop",
  "src/limite.js": "src/limit.js",
  "src/connexion.js": "src/signin.js",
  "connexion": "signin",
  "autorise": "allowed",
  "limite.js": "limit.js",
  "verifier": "check",
  "comptes": "accounts",
  "statut": "status",
};

/** Ces textes ne se remplacent que seuls dans leur ligne : ce sont aussi des bouts de mots. */
const WHOLE = new Set(["revue", "L'", "La ", ", dans ", "429", "course", "Rôle", "le REPL "]);
const FRENCH = /[àâçéèêëîïôùûœ«»]|\b(?:le|les|des|du|une|est|pour|avec|dans)\b/i;

/**
 * Les textes de démonstration, un par élément de la page, espaces de bord compris ou non. Ils passent avant `DEMO`, qui
 * remplace aussi des bouts de phrase.
 */
const TEXTS = {
  "agents/testeur.md": "agents/tester.md",
  "Preview of “nuit-bleue”: 30 s": "Preview of “blue-night”: 30 s",
  // restes de l'interface et des données simulées
  "0,8 s": "0.8 s",
  "Bearer ${METEO_KEY}": "Bearer ${WEATHER_KEY}",
  "after inventaire": "after inventory",
  "Sans agent": "No agent",
  "profil": "profile",
  "rapide · profil default": "fast · profile default",
  "Type “Produit”": "Type “Product”",
  "Type “Ventes”": "Type “Sales”",
  "Resume: Ouvre ventes.csv dans le tableur et ajo…": "Resume: Open sales.csv in the spreadsheet and a…",
  "Folder managed by Neo: “local-atelier”": "Folder managed by Neo: “workshop-premises”",
  "Shared space “local-atelier”": "Shared space “workshop-premises”",
  "Review of skill installer-outils": "Review of skill install-tools",
  "Sources: Registre officiel": "Sources: Official registry",
  "Registre officiel": "Official registry",
  // modèles, agents et fichiers
  "rapide": "fast",
  "raisonnement": "reasoning",
  "approfondi": "deep",
  "demo-rapide": "demo-fast",
  "demo-approfondi": "demo-deep",
  "· demo-rapide": "· demo-fast",
  "Veille": "Watch",
  "projet": "project",
  "projets": "projects",
  "verrou": "lock",
  "ma voix": "my voice",
  "mes-couleurs": "my-colors",
  "Veille techno": "Tech watch",
  "veille-techno": "tech-watch",
  "Messagerie de l'équipe": "Team chat",
  "installer-outils": "install-tools",
  "revue-de-code": "code-review",
  "apprendre": "learn",
  // artefacts
  "Page d'accueil — Atelier Lumen": "Home page — Lumen Studio",
  "Atelier Lumen": "Lumen Studio",
  "Guide de déploiement sur le VPS": "Deployment guide for the VPS",
  "Vidéo : le logo Lumen s'anime": "Video: the Lumen logo comes to life",
  "Notes de réunion — feuille de route CLI": "Meeting notes — CLI roadmap",
  "Notes internes": "Internal notes",
  "Logo Lumen": "Lumen logo",
  "Verrou atomique (lock.rs)": "Atomic lock (lock.rs)",
  "Réalisations": "Work",
  "Des sites qui chargent vite et se lisent bien.": "Sites that load fast and read well.",
  "Studio indépendant : conception, développement et hébergement sobre pour les petites équipes.": "Independent studio: design, development and lean hosting for small teams.",
  "Demander un devis": "Ask for a quote",
  "Temps de chargement": "Loading time",
  "Score d'accessibilité": "Accessibility score",
  "Projets livrés": "Projects delivered",
  "Conception": "Design",
  "Maquettes, contenus et parcours, validés avec vous.": "Mock-ups, content and journeys, agreed with you.",
  "Développement": "Development",
  "Pages statiques, rapides, sans traceur.": "Static pages, fast, without trackers.",
  "Suivi": "Follow-up",
  "Mises à jour et mesures chaque mois.": "Updates and figures every month.",
  "Ce guide installe": "This guide installs",
  "sur un VPS Debian, derrière Tailscale.": "on a Debian VPS, behind Tailscale.",
  "1. Préparer l'hôte": "1. Prepare the host",
  "Créer un utilisateur dédié :": "Create a dedicated user:",
  "Installer Tailscale et rejoindre le tailnet.": "Install Tailscale and join the tailnet.",
  "Ouvrir uniquement le port SSH ; le reste passe par": "Open the SSH port only; everything else goes through",
  "2. Installer le service": "2. Install the service",
  "Étape": "Step",
  "Commande": "Command",
  "Durée": "Time",
  "Binaire": "Binary",
  "Exposition": "Access",
  "Commandes de la boutique": "Orders of the shop",
  "sur sept jours": "over seven days",
  "articles à réassortir": "items to restock",
  "aujourd'hui": "today",
  "lun.": "Mon",
  "mar.": "Tue",
  "mer.": "Wed",
  "jeu.": "Thu",
  "ven.": "Fri",
  "sam.": "Sat",
  "dim.": "Sun",
  // conversations
  "La cause la plus probable est une": "The most likely cause is a",
  "J'ai relu le test qui échoue. La cause la plus probable est une": "I read the failing test. The most likely cause is a",
  "entre deux tâches :": "between two tasks:",
  "cargo test verrou": "cargo test lock",
  "Prépare la page d'accueil du site vitrine.": "Prepare the home page of the showcase site.",
  "Bien noté. Voici comment je procéderais :": "Noted. Here is how I would go about it:",
  "Relire le contexte du projet.": "Read the context of the project again.",
  "Proposer un plan court, que vous validez.": "Suggest a short plan, for you to approve.",
  "Appliquer les changements par petites étapes, en vous montrant chaque diff.": "Apply the changes in small steps, showing you each diff.",
  "Dites-moi si vous voulez que je commence.": "Tell me if you want me to start.",
  "Quitter l'atelier": "Leaving the workshop",
  "Local de l'atelier": "Workshop premises",
  "local-atelier": "workshop-premises",
  "Quel est le préavis pour quitter l'atelier, et que devient le dépôt de garantie ?": "How much notice must we give to leave the workshop, and what happens to the deposit?",
  "préavis résiliation bail charges": "notice termination lease charges",
  "Le préavis est de": "The notice period is",
  "trois mois": "three months",
  ", par lettre recommandée ou remise en main propre (": ", by registered letter or handed over in person (",
  "À savoir avant de partir :": "Good to know before you leave:",
  "le dépôt de garantie est rendu dans les deux mois qui suivent la remise des clés (": "the deposit is paid back within two months of handing over the keys (",
  "la propriétaire a dit accepter un départ plus tôt si un repreneur est trouvé (": "the owner said an earlier departure is fine if a new tenant is found (",
  "bail-atelier.pdf": "workshop-lease.pdf",
  "bail-atelier.pdf, p. 3": "workshop-lease.pdf, p. 3",
  "bail-atelier.pdf, p. 4": "workshop-lease.pdf, p. 4",
  "etat-des-lieux.pdf": "inventory.pdf",
  "visite-octobre.md": "october-visit.md",
  "Voici la": "Here is the",
  "le REPL": "the",
  ", sans serveur": "REPL, without a server",
  "Le serveur et la CLI": "The server and the CLI",
  ": aucune logique d'agent n'est dupliquée.": ": no agent logic is written twice.",
  "Unblock “Corriger le test instable”": "Unblock “Fix the flaky test”",
  "Demande à Léa ses priorités pour la refonte du site, elle n'a pas de compte.": "Ask Léa for her priorities for the new site; she has no account.",
  "Refonte du site : vos priorités": "The new site: your priorities",
  "J'ai préparé quatre questions pour Léa. Envoyez-lui le lien ; je reprendrai quand elle aura répondu.": "I have prepared four questions for Léa. Send her the link; I will carry on once she has answered.",
  "Quatre questions courtes pour préparer la première maquette.": "Four short questions to prepare the first mock-up.",
  "Que doit-on pouvoir faire dès la page d'accueil ?": "What should people be able to do from the home page?",
  "Commander": "Order",
  "Prendre rendez-vous": "Book an appointment",
  "Trouver l'adresse": "Find the address",
  "Le ton du site ?": "The tone of the site?",
  "Chaleureux": "Warm",
  "Sobre": "Plain",
  "Un site que vous aimez, et pourquoi ?": "A site you like, and why?",
  "Quand doit-il être en ligne ?": "When should it be online?",
  "Audit de sécurité du dépôt": "Security audit of the repository",
  "Lecture": "Reading",
  "Vérification": "Checking",
  "Synthèse": "Summary",
  "Reprends le travail de @": "Pick up the work of @",
  "Rédiger les notes d'une version depuis le journal Git": "Write the release notes from the Git log",
  "Relire un fichier et signaler les vrais problèmes": "Read a file and report the real problems",
  "notes-version": "release-notes",
  "/notes-version": "/release-notes",
  "<fichier>": "<file>",
  "Préparer la version 2.0": "Prepare version 2.0",
  "inventaire": "inventory",
  "annonce": "announcement",
  "…deux tâches : - la première écrit le fichier de": "…two tasks: - the first one writes the",
  "; - la seconde le lit avant la fin de l'écriture. Correctif minimal : écrire dans un fich…": "file; - the second one reads it before the write is over. Smallest fix: write to a temporary…",
  "Course sur le fichier de": "Race on the",
  "Vérifier l'écriture atomique du fichier de": "Check the atomic write under the",
  // mode Code
  "Affiche le total du panier TTC": "Show the cart total with tax",
  "atelier/boutique": "studio/shop",
  "api-commandes": "orders-api",
  "livreurs": "couriers",
  "Boutique": "Shop",
  "CLE_PAIEMENT": "PAYMENT_KEY",
  "@npm\napi.exemple.fr": "@npm\napi.example.com",
  "· visiteur-42": "· visitor-42",
  "#31 Le total du panier oublie les frais de port": "#31 The cart total leaves out the shipping costs",
  "#28 Ajouter un mode sombre": "#28 Add a dark mode",
  "Applique le code promo au total du panier": "Apply the promo code to the cart total",
  "Trop de demandes sur l'API": "Too many requests on the API",
  "Connexion des livreurs": "Sign-in of the couriers",
  "Relecture de la page d'accueil": "Home page review",
  "Pose une limite d'essais à la connexion des livreurs": "Limit the sign-in attempts of the couriers",
  "Pose une limite d'essais à la connexion": "Limit the sign-in attempts",
  "Ajoute une limite d'essais sur la connexion": "Limit the sign-in attempts",
  "La connexion refuse maintenant la sixième tentative d'une même adresse en une minute, avec une réponse": "Sign-in now refuses the sixth attempt from the same address within a minute, with a",
  "compte les essais récents.": "counts recent attempts.",
  "l'appelle avant de vérifier le code.": "calls it before checking the code.",
  "Le commit est prêt ; je peux ouvrir la MR si vous le souhaitez.": "The commit is ready; I can open the MR if you like.",
  "Relis cette PR.": "Review this pull request.",
  "La PR applique le code promo au total du panier. L'idée est bonne, mais": "The PR applies the promo code to the cart total. The idea is good, but",
  "les paniers sans code promo sont cassés": "carts without a promo code are broken",
  ": le total devient": ": the total becomes",
  "J'ai préparé deux commentaires, à relire avant de les envoyer.": "I have prepared two comments, for you to read before sending them.",
  "`remise` n'a pas de valeur par défaut : sans code promo, le total devient `NaN`. `remise = 0` suffit.": "`discount` has no default value: without a promo code, the total becomes `NaN`. `discount = 0` is enough.",
  "Une remise de plus de 100 rend le total négatif. Peux-tu la borner, et ajouter un test pour ce cas ?": "A discount above 100 makes the total negative. Can you cap it, and add a test for that case?",
  "src/panier.js:1": "src/cart.js:1",
  "src/panier.js:3": "src/cart.js:3",
  "-export function total(lignes) {": "-export function total(lines) {",
  "-  return lignes.reduce((s, l) => s + l.prix * l.quantite, 0);": "-  return lines.reduce((s, l) => s + l.price * l.quantity, 0);",
  "+export function total(lignes, remise) {": "+export function total(lines, discount) {",
  "+  const somme = lignes.reduce((s, l) => s + l.prix * l.quantite, 0);": "+  const sum = lines.reduce((s, l) => s + l.price * l.quantity, 0);",
  "+  return somme - (somme * remise) / 100;": "+  return sum - (sum * discount) / 100;",
  "Le test": "The test",
  "échouait parce que la": "failed because the",
  "sixième tentative": "sixth attempt",
  "passait encore. C'est corrigé et poussé.": "still went through. It is fixed and pushed.",
  "La durée a maintenant un nom,": "The duration now has a name,",
  ", comme demandé en relecture ; j'ai répondu au commentaire.": ", as the review asked; I answered the comment.",
  "Les contrôles tournent de nouveau, je garde un œil dessus.": "The checks are running again, I am keeping an eye on them.",
  "FENETRE_MS": "WINDOW_MS",
  // comparaison
  "Les dernières commandes d'un client mettent 8 secondes à sortir d'une table de 40 millions de lignes. Quel index créer ?": "The latest orders of a customer take 8 seconds to come out of a table of 40 million rows. Which index should I create?",
  "Un index sur": "An index on",
  "(client_id, date)": "(customer_id, date)",
  "La requête lira directement les dernières commandes du client.": "The query will read the customer's latest orders directly.",
  ", créé": ", created",
  "sans bloquer les écritures": "without blocking writes",
  ": quelques minutes sur 40 millions de lignes. Lancez-le hors d'une transaction.": ": a few minutes for 40 million rows. Run it outside a transaction.",
  "Place": "Space",
  ": environ 1,2 Go. Vérifiez le disque avant.": ": about 1.2 GB. Check the disk first.",
  "En cas d'échec": "If it fails",
  ", l'index reste marqué invalide : supprimez-le puis recommencez.": ", the index stays marked invalid: drop it, then start again.",
  "Comparez ensuite": "Then compare",
  "avant et après.": "before and after.",
  "Ajoutez un index sur la date :": "Add an index on the date:",
  "Le tri sera plus rapide.": "The sort will be faster.",
  "INDEX commandes_client_date": "INDEX orders_customer_date",
  "INDEX CONCURRENTLY commandes_client_date": "INDEX CONCURRENTLY orders_customer_date",
  "INDEX commandes_date": "INDEX orders_date",
  "commandes (client_id,": "orders (customer_id,",
  "commandes (": "orders (",
  // l'écran de l'agent
  "Ouvre ventes.csv dans le tableur et ajoute une lig": "Open sales.csv in the spreadsheet and add a total",
  "Ouvre ventes.csv dans le tableur et ajoute une ligne de total en gras": "Open sales.csv in the spreadsheet and add a total row in bold",
  "La ligne": "The",
  "est ajoutée au tableau, en gras :": "row is added to the table, in bold:",
  "10 510 €": "€10,510",
  "13 850 €": "€13,850",
  "à l'atelier et": "at the workshop and",
  "en ligne.": "online.",
  "Le fichier n'est pas encore enregistré : je le garde en": "The file is not saved yet: shall I keep it as",
  ", pour conserver la mise en forme ?": ", to preserve the formatting?",
  "Préparer l'en-tête du tableau des ventes du mois": "Prepare the header of the monthly sales table",
  // tâches, mémoire, réglages
  "— Trois fichiers à lire, un correctif ciblé et des tests à relancer.": "— Three files to read, one targeted fix and tests to run again.",
  "[12:01] agent démarré\n[12:02] lecture de src/lock.rs\n[12:05] 3 tests échouent : lock_timeout, lock_reentrant, lock_poison\n[12:09] correctif proposé, en attente de revue": "[12:01] agent started\n[12:02] reading src/lock.rs\n[12:05] 3 tests fail: lock_timeout, lock_reentrant, lock_poison\n[12:09] fix proposed, waiting for review",
  "cahier-des-charges-recherche-fulltext-v2-final.pdf": "requirements-full-text-search-v2-final.pdf",
  "Bloquée depuis 3 jours": "Blocked for 3 days",
  "Écrire la page d'accueil avec un titre vraiment très long pour vérifier le retour à la ligne": "Write the home page with a really long title to check how it wraps onto the next line",
  "Sert la page Oracle et délègue le travail aux autres agents : ne pas lui confier de tâche.": "Serves the Oracle page and hands work to the other agents: do not give it tasks.",
  "Retire un doublon : la dernière note répète la première.": "Removes a duplicate: the last note repeats the first one.",
  "Le dépôt principal s'appelle neo-demo ; la branche de travail est": "The main repository is called neo-demo; the working branch is",
  "Les tests se lancent avec": "The tests run with",
  "; la CI tourne sur chaque pull request.": "; the CI runs on every pull request.",
  "Préférer les réponses courtes, en français, avec un exemple de code quand c'est utile.": "Prefer short answers, in English, with a code example when it helps.",
  "Dépôt de travail : neo-demo (branche": "Working repository: neo-demo (branch",
  "Rédaction": "Writing",
  "Développeur": "Developer",
  "Comptes": "Accounts",
  "Refonte du tunnel de commande": "New checkout flow",
  "Rapprocher les factures": "Match the invoices",
  "---\ndescription: Rédiger les notes d'une version depuis le journal Git\nargument-hint: <version>\n---\nRédige les notes de la version $1 à partir des commits depuis la version précédente.\n\n- une ligne par changement visible, sans jargon ;\n- les ruptures en premier ;\n- rien d'inventé : cite le commit.": "---\ndescription: Write the release notes from the Git log\nargument-hint: <version>\n---\nWrite the notes of version $1 from the commits since the previous version.\n\n- one line per visible change, no jargon;\n- breaking changes first;\n- nothing made up: quote the commit.",
  "Installer les outils d'un dépôt avant de lancer ses tests": "Install the tools of a repository before running its tests",
  "Relire une pull request : lire le diff, lancer les tests": "Review a pull request: read the diff, run the tests",
  "Scheduled task finished: Alerte de production": "Scheduled task finished: Production alert",
  "Scheduled task finished: Veille des dépendances": "Scheduled task finished: Dependency watch",
  // Oracle
  ", dans": ", in",
  "est rédigé : 820 mots dans": "is written: 820 words in",
  "La": "The",
  "est prête dans": "is ready in",
  "Newsletter rédigée dans newsletter/decembre.md : trois nouveautés (Oracle, vues Semaine et Calendrier, reprise économe) et un mot de fin. Compte rendu : prête…": "Newsletter written in newsletter/december.md: three new features (Oracle, Week and Calendar views, cheaper resume) and a closing word. Report: ready…",
  "Brouillon écrit dans drafts/article-3.md (820 mots) : introduction, trois étapes de migration, encadré sur les sauvegardes. Compte rendu : article rédigé ; res…": "Draft written in drafts/article-3.md (820 words): introduction, three migration steps, a box about backups. Report: post written; the…",
  "Blog : un article par semaine, ton direct. Newsletter : jamais envoyée sans accord.": "Blog: one post a week, in a direct tone. Newsletter: never sent without approval.",
  // Studio
  "Parcours d'une requête": "The path of a request",
  "Message de la personne": "Message from the person",
  "Outils et serveurs MCP": "Tools and MCP servers",
  "Artefact versionné": "Versioned artifact",
  "Maquette de la page d'accueil": "Mock-up of the home page",
  "Remplace le fond par un coucher de soleil": "Replace the background with a sunset",
  "Présentation du produit": "Product presentation",
  "Compte rendu de la réunion produit": "Minutes of the product meeting",
  "# Compte rendu de la réunion produit\n\n**Date :** 12 décembre · **Présents :** Léa, Karim, Inès\n\n## Décisions\n\n- Le Studio s'ouvre dans l'onglet **Studio** d'un artefact.\n- Les corrections de la personne deviennent une version « vous ».\n- L'agent relit toujours la dernière version avant de la modifier.\n\n## À faire\n\n1. Valider les droits de modification en mode entreprise.\n2. Tester sur téléphone.\n\n> Un document que l'on corrige à la main reste le livrable de l'agent.": "# Minutes of the product meeting\n\n**Date:** 12 December · **Present:** Léa, Karim, Inès\n\n## Decisions\n\n- The Studio opens in the **Studio** tab of an artifact.\n- What the person corrects becomes a “you” version.\n- The agent always reads the latest version before changing it.\n\n## To do\n\n1. Approve the editing rights in enterprise mode.\n2. Try it on a phone.\n\n> A document corrected by hand is still the agent's deliverable.",
  "Date :": "Date:",
  "12 décembre ·": "12 December ·",
  "Présents :": "Present:",
  "Léa, Karim, Inès": "Léa, Karim, Inès",
  "For Léa": "For Léa",
  "Décisions": "Decisions",
  "Le Studio s'ouvre dans l'onglet": "The Studio opens in the",
  "d'un artefact.": "tab of an artifact.",
  "Les corrections de la personne deviennent une version « vous ».": "What the person corrects becomes a “you” version.",
  "L'agent relit toujours la dernière version avant de la modifier.": "The agent always reads the latest version before changing it.",
  "À faire": "To do",
  "Valider les droits de modification en mode entreprise.": "Approve the editing rights in enterprise mode.",
  "Tester sur téléphone.": "Try it on a phone.",
  "Un document que l'on corrige à la main reste le livrable de l'agent.": "A document corrected by hand is still the agent's deliverable.",
  "sequenceDiagram\n  actor P as Personne\n  participant N as Neo\n  participant S as Studio\n  P->>N: « fais-moi un schéma du flux »\n  N->>S: artefact Mermaid (v1)\n  S-->>P: rendu en direct\n  P->>S: corrige un libellé\n  S->>N: version « vous » (v2)\n  N->>S: relit avant de modifier": "sequenceDiagram\n  actor P as Person\n  participant N as Neo\n  participant S as Studio\n  P->>N: “draw me a diagram of the flow”\n  N->>S: Mermaid artifact (v1)\n  S-->>P: live rendering\n  P->>S: corrects a label\n  S->>N: “you” version (v2)\n  N->>S: reads before changing",
  "Personne": "Person",
  "« fais-moi un schéma du flux »": "“draw me a diagram of the flow”",
  "artefact Mermaid (v1)": "Mermaid artifact (v1)",
  "rendu en direct": "live rendering",
  "corrige un libellé": "corrects a label",
  "version « vous » (v2)": "“you” version (v2)",
  "relit avant de modifier": "reads before changing",
  // agents, tâches planifiées, plugins et serveurs MCP
  "Relit un diff sans rien modifier": "Reads a diff without changing anything",
  "Écrit et lance les tests": "Writes and runs the tests",
  "relecteur": "reviewer",
  "testeur": "tester",
  "agents/relecteur.md": "agents/reviewer.md",
  "meteo": "weather",
  "ville": "city",
  "Météo actuelle d'une ville": "Current weather in a city",
  "Nom de la ville": "Name of the city",
  "https://api.exemple.com/v1/meteo?ville={{ville}}": "https://api.example.com/v1/weather?city={{city}}",
  "---\ndescription: Relit un diff sans rien modifier\ntools: [file, search]\nmax_rounds: 12\n---\nTu es un relecteur exigeant. Cherche les bogues, pas le style.": "---\ndescription: Reads a diff without changing anything\ntools: [file, search]\nmax_rounds: 12\n---\nYou are a demanding reviewer. Look for bugs, not style.",
  "Bonjour": "Hello",
  "Bonjour ! Je suis votre assistant": "Hello! I am your assistant",
  ". Je peux lire vos fichiers, lancer des commandes (avec votre accord), chercher sur le web et planifier des tâches.": ". I can read your files, run commands (with your approval), search the web and schedule tasks.",
  "Par quoi voulez-vous commencer ?": "Where would you like to start?",
  "Cause probable : la passerelle de paiement refuse les cartes depuis 15 h 40.\n\n- Taux d'erreur du service paiement : 12 % (0,3 % d'habitude).\n- Les refus viennent tous du même certificat, expiré à 15 h 38.\n- À faire : renouveler ce certificat, puis relancer les paiements en attente.": "Likely cause: the payment gateway has been refusing cards since 3:40 pm.\n\n- Error rate of the payment service: 12% (0.3% as a rule).\n- All the refusals come from the same certificate, which expired at 3:38 pm.\n- To do: renew this certificate, then retry the pending payments.",
  "Je peux planifier cette veille. Proposition :\n\n1. Tous les matins à 8 h 30, résumer les nouveautés des dépendances Rust suivies.\n2. Livrer le résultat dans le salon Équipe.\n3. Ne rien envoyer s'il n'y a aucun changement.\n\nJe crée la tâche dès que vous validez le texte du prompt.": "I can schedule this watch. Suggestion:\n\n1. Every morning at 8:30, sum up what is new in the Rust dependencies we follow.\n2. Deliver the result in the Team room.\n3. Send nothing when nothing has changed.\n\nI will create the task as soon as you approve the text of the prompt.",
  "nuit-bleue": "blue-night",
  "tableau-session": "session-panel",
  "Thème bleu nuit avec une ligne d'état (mod de démonstration)": "Midnight blue theme with a status line (demonstration mod)",
  "Panneau d'état de la session et rappel en fin de tour (mod de démonstration)": "Status panel of the session and a reminder at the end of a turn (demonstration mod)",
  "echo tour terminé >> ~/.neo/tours.log": "echo turn finished >> ~/.neo/turns.log",
  "Cette session": "This session",
  "Modèle": "Model",
  "Profil": "Profile",
  "Appels": "Calls",
  "Jetons (entrée)": "Tokens (in)",
  "Jetons (sortie)": "Tokens (out)",
  "Contexte": "Context",
    "carnet": "contacts",
  "carnet-mcp": "contacts-mcp",
  "agenda-demo": "calendar-demo",
  "meteo-demo": "weather-demo",
  "traducteur": "translator",
  "Cherche un contact par nom.": "Finds a contact by name.",
  "Ajoute un contact au carnet.": "Adds a contact to the address book.",
  "Pages, bases de données et recherche dans l'espace de travail.": "Pages, databases and search in the workspace.",
  "Agenda partagé": "Shared calendar",
  "Consulter et réserver des créneaux dans un agenda d'équipe.": "See and book slots in a team calendar.",
  "Météo France": "Weather France",
  "Prévisions à 7 jours et alertes par commune.": "7-day forecasts and alerts by town.",
  "Hébergeur multi-clients": "Multi-tenant host",
  "L'adresse contient le nom du client.": "The address contains the name of the customer.",
  "Crée un diagramme draw.io à partir de XML.": "Creates a draw.io diagram from XML.",
  "Crée un diagramme à partir d'une description structurée.": "Creates a diagram from a structured description.",
  "Cherche des formes dans les bibliothèques draw.io.": "Finds shapes in the draw.io libraries.",
  "Renvoie la référence du format XML.": "Returns the reference of the XML format.",
  "Claude Sonnet (rédaction)": "Claude Sonnet (writing)",
  "Migration de la base vers PostgreSQL": "Moving the database to PostgreSQL",
  "Audit des dépendances": "Dependency audit",
  "Agenda : lit et crée des événements depuis la conversation (calendrier fictif de démonstration).": "Calendar: reads and creates events from the conversation (made-up calendar, for demonstration).",
  "Serveur MCP local pour interroger un carnet d'adresses (démonstration).": "Local MCP server to query an address book (demonstration).",
  "Prévisions météo par ville, avec un skill pour rédiger le point du matin.": "Weather forecasts by city, with a skill to write the morning report.",
  "Mémoire en wiki : l'agent range ses notes par sujet et les relit au bon moment.": "Memory as a wiki: the agent files its notes by topic and reads them again at the right time.",
  "Relecture de code : checklist de revue et skill de synthèse.": "Code review: a review checklist and a skill to sum up.",
  "Traduction de documents avec glossaire personnalisé.": "Translation of documents with a custom glossary.",
  "clé refusée ou sans droit de lire le solde": "key refused, or not allowed to read the balance",
  "Ajouter une étape de lecture des tests": "Add a step that reads the tests",
  "Système, Veille, Maison, Travail": "System, Watch, Home, Work",
  "chercher_contact": "find_contact",
  "only chercher_contact": "only find_contact",
  "ajouter_contact": "add_contact",
  "/usr/local/bin/carnet-mcp": "/usr/local/bin/contacts-mcp",
  "CARNET_TOKEN": "CONTACTS_TOKEN",
  "x-team: plateforme": "x-team: platform",
  "GOCSPX-exemple-fictif": "GOCSPX-made-up-example",
  "“Rapprocher les factures” is waiting for your approval": "“Match the invoices” is waiting for your approval",
  "Questions for Léa": "Questions for Léa",
  "Copy the key “Messagerie de l'équipe” now: it will not be shown again.": "Copy the key “Team chat” now: it will not be shown again.",
  "Français": "Français",
  "Resume: Ouvre ventes.csv dans le tableur et ajo…": "Resume: Open sales.csv in the spreadsheet and ad…",
};

/** Traduit les données de démonstration affichées par la page, champs et cadres compris ; rend les textes encore en français. */
export async function translateDemo(page) {
  const left = [];
  for (const frame of page.frames()) left.push(...(await frame.evaluate(translateFrame, { demo: DEMO, texts: TEXTS, whole: [...WHOLE], french: FRENCH.source }).catch(() => [])));
  return left;
}

/** S'exécute dans la page. */
function translateFrame({ demo, texts, whole, french }) {
  const pairs = Object.entries(demo).sort((a, b) => b[0].length - a[0].length);
  const only = new Set(whole);
  const left = [];
  const isFrench = new RegExp(french, "i");
  /** Le texte traduit, et s'il reste à vérifier. */
  const said = (raw) => {
    const [to, check] = replaced(raw);
    // L'anglais n'a pas d'espace devant « : ; ! ? », même quand la phrase est coupée par du gras ou du code.
    return [to === raw && !/^\s+[:;!?](?:\s|$)/.test(raw) ? raw : to.replace(/^\s+(?=[:;!?](?:\s|$))/, ""), check];
  };
  const replaced = (raw) => {
    // L'interface pose des espaces insécables devant « : ; ! ? » : les tables, elles, sont écrites avec des espaces ordinaires.
    const text = raw.replaceAll("\u00a0", " ").replaceAll("\u202f", " ");
    const [, before, middle, after] = text.match(/^(\s*)([\s\S]*?)(\s*)$/);
    if (Object.hasOwn(texts, middle)) return [before + texts[middle] + after, false];
    let to = demo[text] ?? text;
    if (to === text) for (const [fr, en] of pairs) if (!only.has(fr) && to.includes(fr)) to = to.replaceAll(fr, en);
    return [to === text ? raw : to, true];
  };
  const seen = (el) => {
    const box = el.getBoundingClientRect();
    return el.checkVisibility() && box.width && box.height && box.top < innerHeight && box.bottom > 0;
  };
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    const el = n.parentElement;
    if (!n.data.trim() || !el || ["SCRIPT", "STYLE", "TEXTAREA"].includes(el.tagName)) continue;
    const [to, check] = said(n.data);
    if (to !== n.data) n.data = to;
    if (check && isFrench.test(to) && seen(el)) left.push(to.trim());
  }
  for (const field of document.querySelectorAll("textarea, input:not([type=password], [type=checkbox], [type=radio], [type=range])")) {
    if (!field.value.trim()) continue;
    const [to, check] = said(field.value);
    if (to !== field.value) field.value = to;
    if (check && isFrench.test(to) && seen(field)) left.push(to.trim());
  }
  return left;
}

/**
 * Pour un terminal, qui ne se retouche pas après coup : les données elles-mêmes sont en anglais. Cette table traduit ce
 * que le faux modèle, le faux GitHub et les données de départ disent, et retraduit ce qu'ils reçoivent.
 */
const WORDS = {
  // noms
  "rapide": "fast",
  "approfondi": "deep",
  "raisonnement": "reasoning",
  "portable": "laptop",
  "atelier/": "studio/",
  "site-vitrine": "showcase-site",
  "api-commandes": "orders-api",
  "boutique": "shop",
  "mobile/livreurs": "mobile/couriers",
  "newsletter/decembre.md": "newsletter/december.md",
  "/equipe": "/team",
  // conversations
  "Peux-tu résumer l'architecture du dépôt ?": "Can you sum up this repository's architecture?",
  "Change le message d'accueil du programme": "Change the program's welcome message",
  "bonjour depuis neo-demo": "hello from neo-demo",
  "bienvenue dans neo-demo": "welcome to neo-demo",
  "Le message est changé.": "The message is changed.",
  "Résume le dépôt d'après @docs/arch": "Sum up the repository from @docs/arch",
  "Voici la **carte du dépôt**, du plus bas niveau au plus haut :": "Here is the **map of the repository**, from the lowest level to the highest:",
  "| Crate | Rôle |": "| Crate | Role |",
  "base SQLite, sessions, projets, réglages": "SQLite database, sessions, projects, settings",
  "boucle d'agent, routage des modèles, compression": "agent loop, model routing, compression",
  "outils exécutés par le démon isolé": "tools run by the isolated daemon",
  "WebSocket JSON-RPC, REST, interface web": "JSON-RPC over WebSocket, REST, web interface",
  "le REPL `neo`, sans serveur": "the `neo` REPL, without a server",
  "Le serveur et la CLI **partagent le même noyau** : aucune logique d'agent n'est dupliquée.": "The server and the CLI **share the same core**: no agent logic is written twice.",
  "Souhaitez-vous le détail d'une crate en particulier ?": "Would you like the details of one crate?",
  "Un test échoue de façon intermittente, une idée ?": "A test fails now and then, any idea?",
  "Peux-tu planifier une veille des dépendances Rust ?": "Can you schedule a watch on the Rust dependencies?",
  "Prépare la page d'accueil du site vitrine.": "Prepare the home page of the showcase site.",
  "Quelles sont les prochaines étapes pour la CLI ?": "What are the next steps for the CLI?",
  "Bonjour, que sais-tu faire ?": "Hello, what can you do?",
  "Architecture du dépôt": "Repository architecture",
  "Test instable (verrou)": "Flaky test (lock)",
  "Veille des dépendances": "Dependency watch",
  "Premiers pas": "First steps",
  "Page d'accueil": "Home page",
  "Feuille de route CLI": "CLI roadmap",
  // Matrix
  "Audite les modules du dépôt en mode Matrix": "Audit the modules of the repository in Matrix mode",
  "Audit lancé : un agent par module, puis une vérification de chaque trouvaille.": "Audit started: one agent per module, then a check of each finding.",
  "Audit des modules du dépôt": "Audit of the repository modules",
  "Lecture": "Reading",
  "Vérification": "Checking",
  "Synthèse": "Summary",
  // mode Code
  "La boutique en ligne : catalogue, panier, paiement": "The online shop: catalogue, cart, payment",
  "L'API des commandes et des stocks": "The API for orders and stock",
  "Le site public": "The public site",
  "L'application des livreurs": "The couriers' app",
  "Ajoute une limite d'essais sur la connexion": "Limit the sign-in attempts",
  "Limite les essais de connexion": "Limit sign-in attempts",
  "La connexion refuse maintenant la sixième tentative d'une même adresse en une minute, avec une réponse **429**.": "Sign-in now refuses the sixth attempt from the same address within a minute, with a **429** response.",
  "` compte les essais récents.": "` counts recent attempts.",
  "` l'appelle avant de vérifier le code.": "` calls it before checking the code.",
  "Le commit est prêt ; je peux ouvrir la PR si vous le souhaitez.": "The commit is ready; I can open the PR if you like.",
  "si vous le souhaitez": "if you like",
  "src/limite.js": "src/limit.js",
  "./limite.js": "./limit.js",
  "src/connexion.js": "src/signin.js",
  "src/panier.js": "src/cart.js",
  "La PR applique le code promo au total du panier. L'idée est bonne, mais **les paniers sans code promo sont cassés** : le total devient `NaN`.": "The PR applies the promo code to the cart total. The idea is good, but **carts without a promo code are broken**: the total becomes `NaN`.",
  "J'ai préparé deux commentaires, à relire avant de les envoyer.": "I have prepared two comments, for you to read before sending them.",
  "avant de les envoyer": "before sending them",
  "`remise` n'a pas de valeur par défaut : sans code promo, le total devient `NaN`. `remise = 0` suffit.": "`discount` has no default value: without a promo code, the total becomes `NaN`. `discount = 0` is enough.",
  "Une remise de plus de 100 rend le total négatif. Peux-tu la borner, et ajouter un test pour ce cas ?": "A discount above 100 makes the total negative. Can you cap it, and add a test for that case?",
  "Applique le code promo au total du panier": "Apply the promo code to the cart total",
  "export function total(lignes, remise) {": "export function total(lines, discount) {",
  "export function total(lignes) {": "export function total(lines) {",
  "const somme = lignes.reduce((s, l) => s + l.prix * l.quantite, 0);": "const sum = lines.reduce((s, l) => s + l.price * l.quantity, 0);",
  "return lignes.reduce((s, l) => s + l.prix * l.quantite, 0);": "return lines.reduce((s, l) => s + l.price * l.quantity, 0);",
  "return somme - (somme * remise) / 100;": "return sum - (sum * discount) / 100;",
  // Oracle
  "Écris l'article 3 du blog et prépare la newsletter de décembre.": "Write article 3 of the blog and prepare the December newsletter.",
  "Écris l'article 3 du blog (thème : migrer vers SQLite), 800 mots, ton du blog.": "Write article 3 of the blog (topic: moving to SQLite), 800 words, in the tone of the blog.",
  "Prépare la newsletter de décembre : les trois nouveautés du mois et un mot de fin.": "Prepare the December newsletter: the three new features of the month and a closing word.",
  "Article 3 du blog": "Blog article 3",
  "Newsletter de décembre": "December newsletter",
  "newsletter de décembre** est prête": "December newsletter** is ready",
  "Brouillon écrit dans `drafts/article-3.md` (820 mots) : introduction, trois étapes de migration, encadré sur les sauvegardes.": "Draft written in `drafts/article-3.md` (820 words): introduction, three migration steps, a box about backups.",
  "**Compte rendu** : article rédigé ; reste à choisir l'image d'en-tête.": "**Report**: article written; the header image is still to be chosen.",
  "` : trois nouveautés (Oracle, vues Semaine et Calendrier, reprise économe) et un mot de fin.": "`: three new features (Oracle, Week and Calendar views, cheaper resume) and a closing word.",
  "Newsletter rédigée dans": "Newsletter written in",
  "**Compte rendu** : prête à l'envoi ; l'envoi attend une validation.": "**Report**: ready to send; sending waits for your approval.",
  "Blog : un article par semaine, ton direct. Newsletter : jamais envoyée sans accord.": "Blog: one post a week, in a direct tone. Newsletter: never sent without approval.",
  // cas de test
  "name: capitale": "name: capital",
  "name: résumé": "name: summary",
  "Quelle est la capitale de l'Australie ?": "What is the capital of Australia?",
  "Résume en une phrase : le camion est en panne, la livraison passe de mardi à jeudi.": "Sum up in one sentence: the truck broke down, the delivery moves from Tuesday to Thursday.",
  "[jeudi]": "[Thursday]",
  "La livraison est reportée à jeudi.": "The delivery is put off until Thursday.",
  "Réponds au format JSON : trois claviers commandés.": "Answer in JSON: three keyboards ordered.",
  '"quantite": 3': '"quantity": 3',
  '"produit": "clavier"': '"product": "keyboard"',
};

/** Traduit (`to`) ou retraduit (`back`) une valeur entière : textes, listes et objets. */
export const words = (() => {
  const table = (pairs) => {
    const sorted = pairs.sort((a, b) => b[0].length - a[0].length);
    const said = Object.fromEntries(sorted);
    const any = new RegExp(sorted.map(([from]) => from.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|"), "g");
    const one = (v) => typeof v === "string" ? v.replace(any, (m) => said[m]) : Array.isArray(v) ? v.map(one) : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, one(x)])) : v;
    return one;
  };
  return { to: table(Object.entries(WORDS)), back: table(Object.entries(WORDS).map(([fr, en]) => [en, fr])) };
})();

// ---------------------------------------------------------------- les étapes, sur l'interface en anglais

const escape = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
/** Ce qu'une étape tape directement en anglais : une recherche dans l'interface, un champ que la page réécrit. */
const TYPED = { "durée": "timeout", "Remplace le fond par un coucher de soleil": "Replace the background with a sunset" };
/** Un texte du dictionnaire en expression : `{0}` vaut n'importe quoi. */
const pattern = (s) => escape(s).replace(/\\\{\d+\\\}/g, ".*").replace(/ /g, "\\s");

let dictionary;
/** Le dictionnaire de l'interface (un simple objet, dont on retire le type pour que Node le lise) et les titres des réglages. */
async function interfaceTexts() {
  if (dictionary) return;
  const source = (await readFile(new URL("../../web/src/lib/i18n.en.ts", import.meta.url), "utf8")).replace("export const EN: Record<string, string> =", "export const EN =");
  dictionary = { ...(await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`)).EN };
  const settings = await readFile(new URL("../../web/src/lib/configMeta.ts", import.meta.url), "utf8");
  for (const [, fr, en] of settings.matchAll(/\["([^"]+)", "([^"]+)"\]/g)) dictionary[fr] ??= en;
}

/**
 * Le libellé anglais d'un libellé français : le même texte ; sinon un modèle qu'il remplit (« Voir 2 commentaires » pour
 * `Voir {0} commentaires`) ; sinon le plus court du dictionnaire qui commence par lui, ou qui le contient.
 */
function label(fr) {
  if (Object.hasOwn(dictionary, fr)) return dictionary[fr];
  const keys = Object.keys(dictionary);
  const filled = keys
    .filter((k) => /\{\d\}/.test(k) && k.replace(/\{\d\}/g, "").trim().length > 5)
    .sort((a, b) => b.length - a.length)
    .map((k) => [k, new RegExp(`^${pattern(k).replaceAll(".*", "(.+)")}$`).exec(fr)])
    .find(([, m]) => m);
  if (filled) {
    const names = [...filled[0].matchAll(/\{(\d)\}/g)].map((m) => m[1]);
    return dictionary[filled[0]].replace(/\{(\d)\}/g, (_, n) => filled[1][names.indexOf(n) + 1]);
  }
  const shortest = (test) => keys.filter(test).sort((a, b) => a.length - b.length)[0];
  const key = shortest((k) => k.startsWith(fr)) ?? (fr.length > 7 ? shortest((k) => k.includes(fr)) : undefined);
  return key && dictionary[key];
}

/** Ce que les étapes cherchent, dans l'une ou l'autre langue : les données de la page restent en français jusqu'à la photo. */
function either(fr, exact = false) {
  if (fr instanceof RegExp) {
    const found = Object.keys(dictionary).filter((k) => fr.test(k)).sort((a, b) => a.length - b.length).slice(0, 4);
    return new RegExp([fr.source, ...found.map((k) => `${fr.source.startsWith("^") ? "^" : ""}${pattern(dictionary[k])}`)].join("|"), "i");
  }
  const en = label(fr) ?? TEXTS[fr] ?? DEMO[fr];
  if (en === undefined) return fr;
  const both = `(?:${pattern(fr)}|${pattern(en)})`;
  return exact ? new RegExp(`^\\s*${both}\\s*$`) : new RegExp(both, "i");
}

/** Les textes d'un sélecteur : `text=…`, `:text("…")` et `:has-text("…")`. */
function selector(css) {
  if (typeof css !== "string") return css;
  if (css.startsWith("text=")) {
    const found = either(css.slice(5));
    return found instanceof RegExp ? `text=/${found.source}/i` : css;
  }
  return css.replace(/:(text|has-text)\((["'])(.*?)\2\)/g, (all, kind, _q, fr) => {
    const en = label(fr);
    return en === undefined ? all : `:is(${all}, :${kind}(${JSON.stringify(en.replace(/\{\d+\}.*/, ""))}))`;
  });
}

const real = new WeakMap();
const options = (o) => o && Object.fromEntries(Object.entries(o).map(([k, v]) => [k, k === "name" || k === "hasText" ? either(v, o.exact) : real.get(v) ?? v]));

/**
 * La page, pour des étapes écrites sur l'interface en français : chaque libellé qu'elles cherchent est aussi cherché en
 * anglais. Une capture anglaise n'a donc pas d'étapes à elle.
 */
export async function inEnglish(page) {
  await interfaceTexts();
  const wrap = (target) => {
    const proxy = new Proxy(target, {
      get(of, name) {
        const value = of[name];
        if (typeof value !== "function") return value;
        return (...args) => {
          let given = args.map((a) => real.get(a) ?? a);
          if (name === "getByRole") given = [args[0], options(args[1])];
          else if (["getByText", "getByLabel", "getByPlaceholder", "getByTitle"].includes(name)) given = [either(args[0], args[1]?.exact)];
          else if (name === "filter") given = [options(args[0])];
          else if (["locator", "waitForSelector", "click", "fill", "frameLocator"].includes(name) && typeof args[0] === "string" && !(name === "fill" && args.length < 2)) given = [selector(args[0]), name === "locator" ? options(args[1]) : args[1], ...args.slice(2)];
          if (name === "fill") given = given.map((v) => TYPED[v] ?? v);
          const result = value.apply(of, given);
          return /^_?(?:Frame)?Locator$/.test(result?.constructor?.name) ? wrap(result) : result;
        };
      },
    });
    real.set(proxy, target);
    return proxy;
  };
  return wrap(page);
}
