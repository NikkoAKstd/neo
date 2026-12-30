// Faux fournisseur OpenAI-compatible, déterministe, pour les captures d'écran : même question, même réponse,
// aucun réseau, aucune clé. Il sert `POST /v1/chat/completions` (flux SSE) et rien d'autre.
//
// Utilisation seule : `node mock-llm.mjs [port]` ; depuis `capture.mjs` : `startMockLlm(port)`.

import http from "node:http";

/** Réponses par motif sur le DERNIER message de l'utilisateur ; la première qui correspond gagne. */
export const REPLIES = [
  [
    /architecture|dépôt|depot/i,
    `Voici la **carte du dépôt**, du plus bas niveau au plus haut :

| Crate | Rôle |
|---|---|
| \`neo-store\` | base SQLite, sessions, projets, réglages |
| \`neo-core\` | boucle d'agent, routage des modèles, compression |
| \`neo-tools\` | outils exécutés par le démon isolé |
| \`neo-server\` | WebSocket JSON-RPC, REST, interface web |
| \`neo-cli\` | le REPL \`neo\`, sans serveur |

Le serveur et la CLI **partagent le même noyau** : aucune logique d'agent n'est dupliquée.

\`\`\`rust
let state = AppState::open(&home).await?;
let session = state.sessions.create(profile, cwd).await?;
\`\`\`

Souhaitez-vous le détail d'une crate en particulier ?`,
  ],
  [
    /WEBHOOK DELIVERY/,
    `**Cause probable** : la passerelle de paiement refuse les cartes depuis 15 h 40.

- Taux d'erreur du service paiement : 12 % (0,3 % d'habitude).
- Les refus viennent tous du même certificat, expiré à 15 h 38.
- À faire : renouveler ce certificat, puis relancer les paiements en attente.`,
  ],
  [
    /\bcron\b|planifi/i,
    `Je peux planifier cette veille. Proposition :

1. **Tous les matins à 8 h 30**, résumer les nouveautés des dépendances Rust suivies.
2. Livrer le résultat dans le salon *Équipe*.
3. Ne rien envoyer s'il n'y a aucun changement.

Je crée la tâche dès que vous validez le texte du prompt.`,
  ],
  [
    /bug|erreur|échec|echec|test/i,
    `J'ai relu le test qui échoue. La cause la plus probable est une **course** entre deux tâches :

- la première écrit le fichier de verrou ;
- la seconde le lit avant la fin de l'écriture.

Correctif minimal : écrire dans un fichier temporaire puis renommer (le renommage est atomique).

\`\`\`diff
-    fs::write(&lock, pid)?;
+    let tmp = lock.with_extension("tmp");
+    fs::write(&tmp, pid)?;
+    fs::rename(&tmp, &lock)?;
\`\`\``,
  ],
  [
    /bonjour|salut|hello|coucou/i,
    `Bonjour ! Je suis votre assistant **Neo**. Je peux lire vos fichiers, lancer des commandes (avec votre accord), chercher sur le web et planifier des tâches.

Par quoi voulez-vous commencer ?`,
  ],
];

export const FALLBACK = `Bien noté. Voici comment je procéderais :

1. Relire le contexte du projet.
2. Proposer un plan court, que vous validez.
3. Appliquer les changements par petites étapes, en vous montrant chaque diff.

Dites-moi si vous voulez que je commence.`;

function lastUserText(body) {
  const msgs = Array.isArray(body.messages) ? body.messages : [];
  for (let i = msgs.length - 1; i >= 0; i--) {
    const m = msgs[i];
    if (m.role !== "user") continue;
    if (typeof m.content === "string") return m.content;
    if (Array.isArray(m.content)) return m.content.filter((p) => p.type === "text").map((p) => p.text).join("\n");
  }
  return "";
}

/** Le plan que le faux modèle soumet (outil `exit_plan_mode`) à une demande de plan de migration, en mode plan. */
export const PLAN_REQUEST = /plan de migration/i;
export const PLAN_MARKDOWN = `## Objectif
Passer le stockage des sessions de fichiers JSON à SQLite, sans perdre d'historique.

## Étapes
1. Lire \`crates/store/src/sessions.rs\` et lister les écritures de fichiers.
2. Ajouter la migration \`0072_sessions.sql\` et l'import des anciens fichiers.
3. Basculer les lectures, puis supprimer l'ancien chemin.
4. Ajouter un test d'import sur un dossier réel.

## Risques
- Import interrompu : l'opération est reprenable (idempotente).
- Sessions très longues : import par lots de 500 messages.`;

const wantsPlan = (body) => {
  const msgs = Array.isArray(body.messages) ? body.messages : [];
  const names = (body.tools ?? []).map((t) => t.function?.name);
  return msgs.at(-1)?.role === "user" && PLAN_REQUEST.test(lastUserText(body)) && names.includes("exit_plan_mode");
};

/** Oracle (page /oracle/) : une demande d'article ou de newsletter est confiée à deux sessions (outil `oracle_delegate`),
 *  puis Oracle répond à son propre appel d'outil et aux rapports qui reviennent. */
export const ORACLE_ASK = /article|newsletter/i;
const ORACLE_CALLS = [
  { title: "Article 3 du blog", project: "site-vitrine", prompt: "Écris l'article 3 du blog (thème : migrer vers SQLite), 800 mots, ton du blog." },
  { title: "Newsletter de décembre", prompt: "Prépare la newsletter de décembre : les trois nouveautés du mois et un mot de fin." },
];
export const ORACLE_AFTER_TOOL = `C'est lancé :

- **Article 3 du blog**, dans *site-vitrine* ;
- **Newsletter de décembre**, nouvelle session.

Je vous rapporte leurs réponses dès qu'elles arrivent.`;
export const ORACLE_AFTER_ARTICLE = `L'**article 3** est rédigé : 820 mots dans \`drafts/article-3.md\`. Il reste à choisir l'image d'en-tête ; je vous en propose trois ?`;
export const ORACLE_AFTER_NEWSLETTER = `La **newsletter de décembre** est prête dans \`newsletter/decembre.md\`. Je ne l'envoie pas sans votre accord : je l'envoie demain à 9 h ?`;
const REPLY_WORK_ARTICLE = `Brouillon écrit dans \`drafts/article-3.md\` (820 mots) : introduction, trois étapes de migration, encadré sur les sauvegardes.

**Compte rendu** : article rédigé ; reste à choisir l'image d'en-tête.`;
const REPLY_WORK_NEWSLETTER = `Newsletter rédigée dans \`newsletter/decembre.md\` : trois nouveautés (Oracle, vues Semaine et Calendrier, reprise économe) et un mot de fin.

**Compte rendu** : prête à l'envoi ; l'envoi attend une validation.`;

function oracleTurn(body) {
  const msgs = Array.isArray(body.messages) ? body.messages : [];
  const names = (body.tools ?? []).map((t) => t.function?.name);
  const last = msgs.at(-1);
  const text = lastUserText(body);
  if (/Work given by Oracle/.test(text) && last?.role === "user") return { text: /newsletter/i.test(text) ? REPLY_WORK_NEWSLETTER : REPLY_WORK_ARTICLE };
  if (!names.includes("oracle_delegate")) return null;
  if (last?.role === "tool") return { text: ORACLE_AFTER_TOOL };
  if (text.startsWith("[Rapport #")) {
    const parts = [];
    if (/« Article/.test(text)) parts.push(ORACLE_AFTER_ARTICLE);
    if (/« Newsletter/.test(text)) parts.push(ORACLE_AFTER_NEWSLETTER);
    return { text: parts.join("\n\n") || ORACLE_AFTER_ARTICLE };
  }
  if (last?.role === "user" && ORACLE_ASK.test(text)) {
    return { calls: ORACLE_CALLS.map((a, i) => ({ index: i, id: `call_oracle_${i}`, type: "function", function: { name: "oracle_delegate", arguments: JSON.stringify(a) } })) };
  }
  return null;
}

/** Le mode Matrix : une demande d'audit devient un appel à `fan_out`, dont chaque agent répond à son rythme. */
const FAN_MODULES = ["auth", "sessions", "config", "migrations", "gateway", "rest", "roles", "events", "router", "budget", "agent", "compress", "tools", "exec", "network", "checkpoints", "skills", "memory", "plugins", "cron", "oracle", "rooms"];
const FAN_SYNTHESIS = "Trois défauts confirmés sur 22 modules.";
function fanTurn(body) {
  const names = (body.tools ?? []).map((t) => t.function?.name);
  // La consigne du mode, ajoutée à la fin de chaque requête, n'est pas un message de la personne.
  const msgs = (body.messages ?? []).filter((m) => !(m.role === "user" && /^\[\w+ mode is ON/.test(m.content)));
  const text = lastUserText({ messages: msgs });
  const last = msgs.at(-1);
  const read = /^Relis le module (\w+)/m.exec(text)?.[1];
  if (read) return { text: JSON.stringify(read.length % 2 ? [`${read} : délai absent`] : read.length > 6 ? [] : [`${read} : entrée non bornée`, `${read} : fuite possible`]), delay: 200 + ((read.charCodeAt(0) * 137) % 700) };
  if (/^Vérifie/m.test(text)) return { text: "Confirmé.", delay: 700 + ((text.length * 211) % 1600) };
  if (/^Rédige la synthèse/m.test(text)) return { text: FAN_SYNTHESIS, delay: 800 };
  if (last?.role === "user" && text.includes(FAN_SYNTHESIS)) return { text: "L'audit est terminé : **trois défauts confirmés** sur 22 modules. Je commence par le délai absent de `cron` ?" };
  if (!names.includes("fan_out") || !/audit/i.test(text)) return null;
  if (last?.role === "tool") return { text: "Audit lancé : un agent par module, puis une vérification de chaque trouvaille." };
  const phases = [
    { name: "Lecture", goal: "Relis le module {item}", items: FAN_MODULES, output_schema: { type: "array", items: { type: "string" } } },
    { name: "Vérification", goal: "Vérifie : {item}", items_from: "Lecture" },
    { name: "Synthèse", goal: "Rédige la synthèse" },
  ];
  return { calls: [{ index: 0, id: "call_fan", type: "function", function: { name: "fan_out", arguments: JSON.stringify({ title: "Audit des modules du dépôt", phases }) } }] };
}

/** Le mode Code : la demande devient des fichiers écrits, un commit, puis un résumé. */
const LIMIT = `const FENETRE_MS = 60_000;
const ESSAIS = 5;
const essais = new Map();

/** Faux quand cette adresse a trop essayé dans la dernière minute. */
export function autorise(adresse, maintenant = Date.now()) {
  const recents = (essais.get(adresse) ?? []).filter((t) => maintenant - t < FENETRE_MS);
  if (recents.length >= ESSAIS) return false;
  essais.set(adresse, [...recents, maintenant]);
  return true;
}
`;
const LOGIN = `import { verifier } from "./comptes.js";
import { autorise } from "./limite.js";

export async function connexion(req) {
  if (!autorise(req.ip)) return { statut: 429 };
  const { email, code } = req.body;
  return verifier(email, code);
}
`;
const CODE_ASK = /limite.*connexion/i;
/** Le suivi d'une PR : la lire, corriger, pousser, répondre. */
function pullTurn(body) {
  const msgs = body.messages ?? [];
  const from = msgs.findLastIndex((m) => m.role === "user" && /\[Pull request #42\]/.test(JSON.stringify(m.content)));
  if (from < 0) return null;
  const step = msgs.slice(from).filter((m) => m.role === "assistant" && m.tool_calls?.length).length;
  const calls = [
    ["code_review", {}],
    ["code_review", { log: 3 }],
    ["terminal", { command: "mkdir -p src && printf 'export const FENETRE_MS = 60_000;\\n' > src/fenetre.js && git add -A && git commit -q -m 'Nomme la fenêtre et corrige la limite'" }],
    ["code_remote", { action: "push" }],
    ["code_remote", { action: "reply", comment: "r12", body: "C'est fait : la durée s'appelle `FENETRE_MS`." }],
  ];
  if (calls[step]) return { calls: [{ index: 0, id: `call_pull_${step}`, type: "function", function: { name: calls[step][0], arguments: JSON.stringify(calls[step][1]) } }] };
  return { text: "Le test `tests` échouait parce que la **sixième tentative** passait encore. C'est corrigé et poussé.\n\n- La durée a maintenant un nom, `FENETRE_MS`, comme demandé en relecture ; j'ai répondu au commentaire.\n- Les contrôles tournent de nouveau, je garde un œil dessus." };
}
/** Une issue confiée : la lire, faire le travail, ouvrir la PR. */
function issueTurn(body) {
  const msgs = body.messages ?? [];
  const from = msgs.findLastIndex((m) => m.role === "user" && /\[Issue #31\]/.test(JSON.stringify(m.content)));
  if (from < 0) return null;
  const step = msgs.slice(from).filter((m) => m.role === "assistant" && m.tool_calls?.length).length;
  const calls = [
    ["code_review", { issue: true }],
    ["terminal", { command: "printf 'export const FRAIS_DE_PORT = 4.9;\\n' > src/livraison.js && git add -A && git commit -q -m 'Ajoute les frais de port au total du panier'" }],
    ["code_remote", { action: "pull_request", title: "Ajoute les frais de port au total du panier", body: "Le total affiché comprend maintenant la livraison." }],
  ];
  if (calls[step]) return { calls: [{ index: 0, id: `call_issue_${step}`, type: "function", function: { name: calls[step][0], arguments: JSON.stringify(calls[step][1]) } }] };
  return { text: "La PR est ouverte : le total du panier comprend maintenant les **frais de port**. Je suis ses contrôles et ses relectures." };
}
/** La PR d'une collègue : la lire, et préparer les commentaires. */
function reviewTurn(body) {
  const msgs = body.messages ?? [];
  const from = msgs.findLastIndex((m) => m.role === "user" && /Relis cette PR|Review this pull request/.test(JSON.stringify(m.content)));
  if (from < 0) return null;
  const step = msgs.slice(from).filter((m) => m.role === "assistant" && m.tool_calls?.length).length;
  const calls = [
    ["code_review", {}],
    ["code_review", { file: "src/panier.js" }],
    ["review_comments", { comments: [
      { path: "src/panier.js", line: 1, body: "`remise` n'a pas de valeur par défaut : sans code promo, le total devient `NaN`. `remise = 0` suffit." },
      { path: "src/panier.js", line: 3, body: "Une remise de plus de 100 rend le total négatif. Peux-tu la borner, et ajouter un test pour ce cas ?" },
    ] }],
  ];
  if (calls[step]) return { calls: [{ index: 0, id: `call_review_${step}`, type: "function", function: { name: calls[step][0], arguments: JSON.stringify(calls[step][1]) } }] };
  return { text: "La PR applique le code promo au total du panier. L'idée est bonne, mais **les paniers sans code promo sont cassés** : le total devient `NaN`.\n\nJ'ai préparé deux commentaires, à relire avant de les envoyer." };
}
function codeTurn(body) {
  const names = (body.tools ?? []).map((t) => t.function?.name);
  if (names.includes("review_comments")) {
    const review = reviewTurn(body);
    if (review) return review;
  }
  if (names.includes("code_review")) {
    const pull = pullTurn(body) ?? issueTurn(body);
    if (pull) return pull;
  }
  if (!CODE_ASK.test(lastUserText(body)) || !names.includes("write_file")) return null;
  const msgs = body.messages ?? [];
  const from = msgs.findLastIndex((m) => m.role === "user" && CODE_ASK.test(JSON.stringify(m.content)));
  const step = msgs.slice(from).filter((m) => m.role === "assistant" && m.tool_calls?.length).length;
  const call = (name, args) => ({ calls: [{ index: 0, id: `call_code_${step}`, type: "function", function: { name, arguments: JSON.stringify(args) } }] });
  if (step === 0) return call("write_file", { path: "src/limite.js", content: LIMIT });
  if (step === 1) return call("read_file", { path: "src/connexion.js" });
  if (step === 2) return call("write_file", { path: "src/connexion.js", content: LOGIN });
  if (step === 3) return call("terminal", { command: "git add -A && git commit -q -m 'Limite les essais de connexion' && git log --oneline -2" });
  const pr = /merge request/.test(JSON.stringify(msgs[0])) ? "MR" : "PR";
  return { text: `La connexion refuse maintenant la sixième tentative d'une même adresse en une minute, avec une réponse **429**.\n\n- \`src/limite.js\` compte les essais récents.\n- \`src/connexion.js\` l'appelle avant de vérifier le code.\n\nLe commit est prêt ; je peux ouvrir la ${pr} si vous le souhaitez.` };
}

/** Un vrai tableur, sur l'écran de l'agent (outil `computer`) : ouvrir le fichier, ajouter le total, le mettre en gras. */
const SALES_EN = "Month,Workshop,Online\nJuly,1840,2210\nAugust,1520,2480\nSeptember,2130,2690\nOctober,2380,3050\nNovember,2640,3420\n";
const SALES = "Mois,Atelier,En ligne\nJuillet,1840,2210\nAoût,1520,2480\nSeptembre,2130,2690\nOctobre,2380,3050\nNovembre,2640,3420\n";
function screenTurn(body, english) {
  const msgs = body.messages ?? [];
  const names = (body.tools ?? []).map((t) => t.function?.name);
  const from = msgs.findLastIndex((m) => m.role === "user" && /ventes\.csv/.test(JSON.stringify(m.content)));
  if (from < 0 || !names.includes("computer")) return null;
  const step = msgs.slice(from).filter((m) => m.role === "assistant" && m.tool_calls?.length).length;
  // Un écran est une image : son contenu ne se traduit pas après coup.
  const file = english ? "sales.csv" : "ventes.csv";
  const does = (action, more) => ["computer", { action, ...more }];
  const calls = [
    ["write_file", { path: file, content: english ? SALES_EN : SALES }],
    does("open", { app: "libreoffice-calc", file }),
    does("key", { keys: "Enter" }),
    does("wait", { seconds: 2 }),
    does("key", { keys: "ctrl+End" }),
    does("key", { keys: "Down" }),
    does("key", { keys: "Home" }),
    does("type", { text: "Total\t=SUM(B2:B6)\t=SUM(C2:C6)\n" }),
    does("key", { keys: "Up" }),
    does("key", { keys: "ctrl+shift+Right" }),
    does("key", { keys: "ctrl+b" }),
  ];
  if (calls[step]) return { calls: [{ index: 0, id: `call_screen_${step}`, type: "function", function: { name: calls[step][0], arguments: JSON.stringify(calls[step][1]) } }] };
  return { text: "La ligne **Total** est ajoutée au tableau, en gras : **10 510 €** à l'atelier et **13 850 €** en ligne.\n\nLe fichier n'est pas encore enregistré : je le garde en `.ods`, pour conserver la mise en forme ?" };
}

/** La même question à trois modèles (`compareStack` dans `capture.mjs`) : chacun répond à sa façon, à son rythme. */
const COMPARED = {
  "demo-rapide": { delay: 300, usage: [310, 96], text: "Un index sur `(client_id, date)` :\n\n```sql\nCREATE INDEX commandes_client_date\n  ON commandes (client_id, date DESC);\n```\n\nLa requête lira directement les dernières commandes du client." },
  "demo-approfondi": { delay: 2600, usage: [310, 412], text: "Un index sur `(client_id, date)`, créé **sans bloquer les écritures** :\n\n```sql\nCREATE INDEX CONCURRENTLY commandes_client_date\n  ON commandes (client_id, date DESC);\n```\n\n- **Durée** : quelques minutes sur 40 millions de lignes. Lancez-le hors d'une transaction.\n- **Place** : environ 1,2 Go. Vérifiez le disque avant.\n- **En cas d'échec**, l'index reste marqué invalide : supprimez-le puis recommencez.\n\nComparez ensuite `EXPLAIN ANALYZE` avant et après." },
  "demo-local": { delay: 900, usage: [310, 64], text: "Ajoutez un index sur la date :\n\n```sql\nCREATE INDEX commandes_date\n  ON commandes (date);\n```\n\nLe tri sera plus rapide." },
};
/** Les cas de `cas.yaml` (`compareStack`) : le petit modèle local en rate un. */
const EVALUATED = [
  [/capitale de l'Australie/, { "demo-local": "Sydney." }, "Canberra."],
  [/Résume en une phrase/, {}, "La livraison est reportée à jeudi."],
  [/au format JSON/, {}, '{"produit": "clavier", "quantite": 3}'],
];
/** L'essai d'un modèle (`Agent::probe`) : appeler `ping`, ce que le petit modèle local ne sait pas faire. */
function probedTurn(body) {
  if (!/connection test/.test(lastUserText(body))) return null;
  const known = COMPARED[body.model];
  const usage = [92, 14];
  if (body.model === "demo-local" || !body.tools?.length) return { delay: 700, usage, text: "pong" };
  return { delay: known?.delay ?? 200, usage, calls: [{ index: 0, id: "call_ping", type: "function", function: { name: "ping", arguments: "{}" } }] };
}
function comparedTurn(body) {
  const said = EVALUATED.find(([re]) => re.test(lastUserText(body)));
  if (said && COMPARED[body.model]) {
    const { delay, usage } = COMPARED[body.model];
    return { delay, usage: [1800, usage[1]], text: said[1][body.model] ?? said[2] };
  }
  return /40 millions de lignes/.test(lastUserText(body)) ? COMPARED[body.model] ?? null : null;
}

/** L'ordinateur prêté par `neo computer share` : regarder, puis ajouter une ligne au tableau qui y est ouvert. */
function lentTurn(body) {
  const msgs = body.messages ?? [];
  const from = msgs.findLastIndex((m) => m.role === "user" && /mois de décembre/.test(JSON.stringify(m.content)));
  if (from < 0) return null;
  const step = msgs.slice(from).filter((m) => m.role === "assistant" && m.tool_calls?.length).length;
  const calls = [
    { action: "screenshot" },
    { action: "key", keys: "ctrl+End" },
    { action: "key", keys: "Down" },
    { action: "key", keys: "Home" },
    { action: "key", keys: "alt+Tab" },
    { action: "type", text: "Décembre\t2890\t3710\n" },
    { action: "wait", seconds: 1 },
  ];
  if (calls[step]) return { calls: [{ index: 0, id: `call_lent_${step}`, type: "function", function: { name: "computer", arguments: JSON.stringify({ on: "person", ...calls[step] }) } }] };
  return { text: "Le mois de **décembre** est dans votre tableau." };
}

/** Une question sur les documents d'un projet : les chercher, puis répondre avec les liens que l'outil a rendus. */
function documentsTurn(body) {
  const msgs = body.messages ?? [];
  const names = (body.tools ?? []).map((t) => t.function?.name);
  const from = msgs.findLastIndex((m) => m.role === "user" && /préavis/i.test(JSON.stringify(m.content)));
  if (from < 0 || !names.includes("search_files")) return null;
  const found = msgs.slice(from).find((m) => m.role === "tool");
  if (!found) return { calls: [{ index: 0, id: "call_documents", type: "function", function: { name: "search_files", arguments: JSON.stringify({ pattern: "préavis résiliation bail charges", target: "documents" }) } }] };
  const link = (re) => /\[[^\]]+\]\([^)]+\)/.exec(JSON.stringify(found.content).split("\\n").find((l) => re.test(l)) ?? "")?.[0] ?? "(source absente)";
  return { text: `Le préavis est de **trois mois**, par lettre recommandée ou remise en main propre (${link(/bail-atelier\.pdf, p\. 3/)}).\n\nÀ savoir avant de partir :\n\n- le dépôt de garantie est rendu dans les deux mois qui suivent la remise des clés (${link(/bail-atelier\.pdf, p\. 4/)}) ;\n- la propriétaire a dit accepter un départ plus tôt si un repreneur est trouvé (${link(/visite-octobre\.md/)}).` };
}

/** `neo --tools local` : changer le message du programme, puis le vérifier par une commande ; une carte pour chaque. */
function folderTurn(body) {
  const msgs = body.messages ?? [];
  const names = (body.tools ?? []).map((t) => t.function?.name);
  const from = msgs.findLastIndex((m) => m.role === "user" && /message d'accueil/.test(JSON.stringify(m.content)));
  if (from < 0 || !names.includes("write_file")) return null;
  const step = msgs.slice(from).filter((m) => m.role === "assistant" && m.tool_calls?.length).length;
  const [name, args] = [
    ["read_file", { path: "src/main.rs" }],
    ["write_file", { path: "src/main.rs", content: 'fn main() {\n    println!("bienvenue dans neo-demo");\n}\n' }],
    ["shell_exec", { command: "rustc src/main.rs -o /tmp/neo-demo && /tmp/neo-demo" }],
  ][step] ?? [];
  if (!name) return { text: "Le message est changé." };
  return { calls: [{ index: 0, id: `call_folder_${step}`, type: "function", function: { name, arguments: JSON.stringify(args) } }] };
}

export function replyFor(text) {
  for (const [re, reply] of REPLIES) if (re.test(text)) return reply;
  return FALLBACK;
}

/** Découpe en petits morceaux (mots) pour que le flux ressemble à un vrai modèle. */
const chunks = (s) => s.match(/\S+\s*|\s+/g) ?? [s];

/** `english` : le tableur est en anglais. `words` : tout l'est, demandes et réponses (english.mjs). */
export function startMockLlm(port = 0, { english = false, words = { to: (x) => x, back: (x) => x } } = {}) {
  const server = http.createServer((req, res) => {
    if (req.method !== "POST" || !req.url?.endsWith("/chat/completions")) {
      res.writeHead(404).end();
      return;
    }
    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", async () => {
      const body = words.back(JSON.parse(raw || "{}"));
      const oracle = words.to(probedTurn(body) ?? comparedTurn(body) ?? oracleTurn(body) ?? fanTurn(body) ?? codeTurn(body) ?? lentTurn(body) ?? screenTurn(body, english) ?? documentsTurn(body) ?? folderTurn(body));
      if (oracle?.delay) await new Promise((r) => setTimeout(r, oracle.delay));
      const text = oracle?.text ?? words.to(replyFor(lastUserText(body)));
      const model = words.to(body.model ?? "demo-model");
      const base = { id: "chatcmpl-demo", object: "chat.completion.chunk", created: 1_700_000_000, model };
      if (!body.stream) {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ ...base, object: "chat.completion", choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }], usage: { prompt_tokens: 420, completion_tokens: 160, total_tokens: 580 } }));
        return;
      }
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      const send = (o) => res.write(`data: ${JSON.stringify(o)}\n\n`);
      if (oracle?.calls) {
        send({ ...base, choices: [{ index: 0, delta: { role: "assistant", content: "", tool_calls: oracle.calls }, finish_reason: null }] });
        send({ ...base, choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] });
        send({ ...base, choices: [], usage: { prompt_tokens: 2100, completion_tokens: 140, total_tokens: 2240 } });
        res.end("data: [DONE]\n\n");
        return;
      }
      if (wantsPlan(body)) {
        const call = { index: 0, id: "call_plan", type: "function", function: { name: "exit_plan_mode", arguments: JSON.stringify({ plan: PLAN_MARKDOWN }) } };
        send({ ...base, choices: [{ index: 0, delta: { role: "assistant", content: "", tool_calls: [call] }, finish_reason: null }] });
        send({ ...base, choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] });
        send({ ...base, choices: [], usage: { prompt_tokens: 1800, completion_tokens: 220, total_tokens: 2020 } });
        res.end("data: [DONE]\n\n");
        return;
      }
      send({ ...base, choices: [{ index: 0, delta: { role: "assistant", content: "" }, finish_reason: null }] });
      for (const c of chunks(text)) {
        send({ ...base, choices: [{ index: 0, delta: { content: c }, finish_reason: null }] });
        await new Promise((r) => setTimeout(r, 4));
      }
      send({ ...base, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] });
      const [read, wrote] = oracle?.usage ?? [2400, 180];
      send({ ...base, choices: [], usage: { prompt_tokens: read, completion_tokens: wrote, total_tokens: read + wrote } });
      res.end("data: [DONE]\n\n");
    });
  });
  return new Promise((resolve) =>
    server.listen(port, "127.0.0.1", () => resolve({ server, port: server.address().port, close: () => new Promise((r) => server.close(r)) })),
  );
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const { port } = await startMockLlm(Number(process.argv[2] ?? 0));
  console.log(`mock LLM sur http://127.0.0.1:${port}/v1`);
}
