// Les textes et les écrans de l'accueil, dans les deux langues.
import chat from "../../../docs/assets/screenshots/web/chat-conversation-en.png";
import chatFr from "../../../docs/assets/screenshots/web/chat-conversation.png";
import code from "../../../docs/assets/screenshots/web/code-session-en.png";
import codeFr from "../../../docs/assets/screenshots/web/code-session.png";
import oracle from "../../../docs/assets/screenshots/web/oracle-en.png";
import oracleFr from "../../../docs/assets/screenshots/web/oracle.png";
import rooms from "../../../docs/assets/screenshots/web/rooms-en.png";
import roomsFr from "../../../docs/assets/screenshots/web/rooms.png";
import tasks from "../../../docs/assets/screenshots/web/kanban-en.png";
import tasksFr from "../../../docs/assets/screenshots/web/kanban.png";
import terminal from "../../../docs/assets/screenshots/cli/repl-en.png";
import terminalFr from "../../../docs/assets/screenshots/cli/repl.png";

export type Demo = Record<"label" | "ask" | "found" | "what" | "command" | "allow" | "refuse" | "ran" | "output" | "done" | "refused" | "kept" | "again" | "note", string>;
export type Stop = { name: string; text: string; page: string; image: string; alt: string };

const en = {
  title: "An AI agent that lives on your machine and asks before it acts",
  lede: "neo reads and writes files, runs commands, searches the web and works on your repositories. You talk to it from a browser, a terminal or your editor. Every risky action waits for your yes.",
  install: "Install neo",
  source: "Source code",
  terms: "Free software under the MIT license, written in Rust.",
  demo: {
    label: "Example of an approval",
    ask: "The tests are red since this morning. Can you look?",
    found: "The lockfile no longer matches package.json. I can regenerate it and run the tests again.",
    what: "neo wants to run a command in ~/shop",
    command: "npm install && npm test",
    allow: "Allow once",
    refuse: "Refuse",
    ran: "Allowed once, in ~/shop",
    output: "42 tests passed",
    done: "The tests pass again. The change is in package-lock.json, not committed yet.",
    refused: "Refused: nothing was run",
    kept: "Understood, I did not touch anything. The command is above if you prefer to run it yourself.",
    again: "Try the other answer",
    note: "Try it: nothing runs on this page.",
  },
  tourTitle: "One agent, wherever you work",
  more: "Read more",
  tour: [
    { name: "Chat", text: "Ask, attach files, compare models. Close the tab: the answer goes on without you.", page: "web/chat", image: chat, alt: "A conversation with an answer in Markdown" },
    { name: "Code", text: "Pick a GitHub or GitLab repository and a branch. neo works on it, opens the pull request and follows its checks.", page: "web/code", image: code, alt: "A Code session on a repository" },
    { name: "Terminal", text: "The same conversations from the command line, or one question inside a script.", page: "cli", image: terminal, alt: "neo in a terminal" },
    { name: "Rooms", text: "Several agents, each with its own model and permissions, in one conversation.", page: "web/projects", image: rooms, alt: "A room where several agents answer each other" },
    { name: "Tasks", text: "A board whose cards are handed to your agents, and jobs that run every morning.", page: "web/projects#tasks", image: tasks, alt: "The task board" },
    { name: "Oracle", text: "A single assistant that hands out the work, follows it and sums it up.", page: "oracle", image: oracle, alt: "Oracle and the work it follows" },
  ],
  privacyTitle: "What leaves your machine",
  privacy: [
    ["Your messages to the model", "They go to the provider you chose, with the files the agent reads for you. With a local model, they go nowhere."],
    ["Your conversations, memory and documents", "They stay in one folder, on your machine. There is no account with us, and nothing is sent to us."],
    ["Your keys", "On a server, the agent never sees them: its commands run under another user, away from your secrets. In your editor, they run under your own account."],
  ],
  whereTitle: "Where to run it",
  where: [
    ["installation/vps-linux", "Linux server", "Your agent everywhere, phone included, through Tailscale."],
    ["installation/docker-compose", "docker compose", "A server and a domain name: people sign in with a passkey."],
    ["installation/local", "Your own machine", "The terminal and the editor, without a server. The quickest to try."],
    ["installation/docker-sandboxes", "Docker Sandboxes", "Everything on a Mac or a PC, isolated tools included."],
    ["installation/kubernetes-tailscale", "Kubernetes and Tailscale", "A cluster, for a team already on Tailscale."],
    ["installation/kubernetes-sso", "Kubernetes and SSO", "A cluster behind the company directory."],
  ],
  whereHint: "Docker Sandboxes and Kubernetes are recent: each page says what has been tried for real.",
  mapTitle: "All the documentation",
  license: "MIT license",
  disclaimer: "Disclaimer",
  security: "Report a vulnerability",
};

const fr: typeof en = {
  title: "Un agent IA qui vit chez vous et demande avant d'agir",
  lede: "neo lit et écrit des fichiers, lance des commandes, cherche sur le web et travaille sur vos dépôts. Vous lui parlez depuis un navigateur, un terminal ou votre éditeur. Chaque action risquée attend votre accord.",
  install: "Installer neo",
  source: "Code source",
  terms: "Logiciel libre sous licence MIT, écrit en Rust.",
  demo: {
    label: "Exemple d'approbation",
    ask: "Les tests sont rouges depuis ce matin. Tu peux regarder ?",
    found: "Le fichier de verrouillage ne correspond plus à package.json. Je peux le régénérer et relancer les tests.",
    what: "neo veut lancer une commande dans ~/shop",
    command: "npm install && npm test",
    allow: "Autoriser une fois",
    refuse: "Refuser",
    ran: "Autorisée une fois, dans ~/shop",
    output: "42 tests passed",
    done: "Les tests passent de nouveau. Le changement est dans package-lock.json, pas encore commité.",
    refused: "Refusée : rien n'a été lancé",
    kept: "Entendu, je n'ai touché à rien. La commande est au-dessus si vous préférez la lancer vous-même.",
    again: "Essayer l'autre réponse",
    note: "Essayez : rien ne tourne sur cette page.",
  },
  tourTitle: "Un seul agent, là où vous travaillez",
  more: "En savoir plus",
  tour: [
    { name: "Chat", text: "Posez une question, joignez des fichiers, comparez des modèles. Fermez l'onglet : la réponse continue sans vous.", page: "web/chat", image: chatFr, alt: "Une conversation avec une réponse en Markdown" },
    { name: "Code", text: "Choisissez un dépôt GitHub ou GitLab et une branche. neo y travaille, ouvre la pull request et suit ses contrôles.", page: "web/code", image: codeFr, alt: "Une session de code sur un dépôt" },
    { name: "Terminal", text: "Les mêmes conversations en ligne de commande, ou une question au milieu d'un script.", page: "cli", image: terminalFr, alt: "neo dans un terminal" },
    { name: "Salons", text: "Plusieurs agents, chacun avec son modèle et ses droits, dans une même conversation.", page: "web/projects", image: roomsFr, alt: "Un salon où plusieurs agents se répondent" },
    { name: "Tâches", text: "Un tableau dont les cartes sont confiées à vos agents, et des tâches qui partent chaque matin.", page: "web/projects#tâches", image: tasksFr, alt: "Le tableau des tâches" },
    { name: "Oracle", text: "Un seul interlocuteur qui répartit le travail, le suit et vous le résume.", page: "oracle", image: oracleFr, alt: "Oracle et le travail qu'il suit" },
  ],
  privacyTitle: "Ce qui sort de votre machine",
  privacy: [
    ["Vos messages au modèle", "Ils partent chez le fournisseur que vous avez choisi, avec les fichiers que l'agent lit pour vous. Avec un modèle local, ils ne partent nulle part."],
    ["Vos conversations, votre mémoire, vos documents", "Ils restent dans un dossier, sur votre machine. Il n'y a pas de compte chez nous, et rien ne nous est envoyé."],
    ["Vos clés", "Sur un serveur, l'agent ne les voit jamais : ses commandes tournent sous un autre utilisateur, à l'écart de vos secrets. Dans votre éditeur, elles tournent sous votre compte."],
  ],
  whereTitle: "Où le faire tourner",
  where: [
    ["installation/vps-linux", "Serveur Linux", "Votre agent partout, téléphone compris, par Tailscale."],
    ["installation/docker-compose", "docker compose", "Un serveur et un nom de domaine : connexion par clé d'accès."],
    ["installation/local", "Votre machine", "Le terminal et l'éditeur, sans serveur. Le plus rapide à essayer."],
    ["installation/docker-sandboxes", "Docker Sandboxes", "Tout sur un Mac ou un PC, outils isolés compris."],
    ["installation/kubernetes-tailscale", "Kubernetes et Tailscale", "Un cluster, pour une équipe déjà sur Tailscale."],
    ["installation/kubernetes-sso", "Kubernetes et SSO", "Un cluster derrière l'annuaire de l'entreprise."],
  ],
  whereHint: "Docker Sandboxes et Kubernetes sont récents : chaque page dit ce qui a été essayé en vrai.",
  mapTitle: "Toute la documentation",
  license: "Licence MIT",
  disclaimer: "Avertissement",
  security: "Signaler une vulnérabilité",
};

export const copy = { en, fr };
