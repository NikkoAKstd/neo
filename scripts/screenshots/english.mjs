// Les captures en anglais (README.md, accueil du site) : la même démonstration, l'interface en anglais. L'interface se
// traduit elle-même (langue du navigateur) ; les données de démonstration (seed.mjs, mock-llm.mjs) sont en français, et
// c'est cette table qui les traduit dans la page, juste avant la photo. Un texte français oublié est signalé.

const DEMO = {
  // sous-agents
  "Un test échoue de façon intermittente, une idée ?": "A test fails now and then, any idea?",
  "Trouver pourquoi le test du verrou échoue une fois sur vingt": "Find why the lock test fails one time in twenty",
  "Je lis le test, puis je le relance en boucle pour voir l'échec.": "I read the test, then run it in a loop to see the failure.",
  "Deux fils passent ensemble : la lecture et l'écriture du drapeau sont séparées.": "Two threads get through together: the flag is read and written in two steps.",
  // conversations
  "Peux-tu résumer l'architecture du dépôt ?": "Can you sum up the architecture of the repository?",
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
  "limite": "limit",
  "verifier": "check",
  "comptes": "accounts",
  "statut": "status",
};

/** Ces textes ne se remplacent que seuls dans leur ligne : ce sont aussi des bouts de mots. */
const WHOLE = new Set(["revue", "L'", "La ", ", dans ", "429", "course", "Rôle", "le REPL "]);
const FRENCH = /[àâçéèêëîïôùûœ«»]|\b(?:le|les|des|du|une|est|pour|avec|dans)\b/i;

/** Traduit les données de démonstration affichées par la page ; rend les textes encore en français. */
export function translateDemo(page) {
  return page.evaluate(({ demo, whole, french }) => {
    const pairs = Object.entries(demo).sort((a, b) => b[0].length - a[0].length);
    const only = new Set(whole);
    const left = [];
    const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {
      if (!n.data.trim() || ["SCRIPT", "STYLE"].includes(n.parentElement?.tagName)) continue;
      // L'interface pose des espaces insécables devant « : ; ! ? » : la table, elle, est écrite avec des espaces ordinaires.
      const said = n.data.replaceAll("\u00a0", " ");
      let to = demo[said] ?? said;
      if (to === said) for (const [fr, en] of pairs) if (!only.has(fr) && to.includes(fr)) to = to.replaceAll(fr, en);
      if (to !== said) n.data = to;
      const box = n.parentElement.getBoundingClientRect();
      if (new RegExp(french, "i").test(n.data) && n.parentElement.checkVisibility() && box.width && box.height && box.top < innerHeight && box.bottom > 0) left.push(n.data.trim().slice(0, 80));
    }
    return left;
  }, { demo: DEMO, whole: [...WHOLE], french: FRENCH.source });
}
