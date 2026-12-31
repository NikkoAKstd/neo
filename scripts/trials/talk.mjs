// Parle à un neo installé, comme la page web : jeton, WebSocket, réponse, carte d'approbation (Node 22).
//
// Usage : node talk.mjs say TITRE        une conversation, avec sa réponse
//         node talk.mjs tool TITRE       une commande approuvée, lancée par le démon isolé : son utilisateur est contrôlé
//         node talk.mjs leave TITRE      une commande approuvée laisse un fichier dans l'espace de travail
//         node talk.mjs left TITRE       ce fichier est toujours là
//         node talk.mjs delegate TITRE   un sous-agent lance une commande : dans son propre pod, sur les mêmes fichiers
//         node talk.mjs kept TITRE...    ces conversations sont là, avec leurs messages
//         node talk.mjs page             la page web est servie
//         node talk.mjs agent NOM        crée un agent
// NEO_ORIGIN (http://127.0.0.1:9119), NEO_LOGIN, NEO_IDENTITY_HEADER (l'en-tête que pose Tailscale ou le SSO) ;
// NEO_TOOLS_UID : l'utilisateur attendu des outils (neo-tools) ; NEO_AGENT : l'agent à qui parler (celui d'office sinon) ;
// NEO_COOKIE : la session ouverte par une clé d'accès (passkey.mjs), à la place de l'en-tête d'identité.
import { connect } from "../screenshots/client.mjs";
import { REPLY } from "./fake-model.mjs";

const origin = process.env.NEO_ORIGIN ?? "http://127.0.0.1:9119";
const [action, ...titles] = process.argv.slice(2);
const profile = process.env.NEO_AGENT || undefined;
const cookie = process.env.NEO_COOKIE || undefined;
const check = (ok, why) => {
  if (!ok) throw new Error(why);
};

async function main() {
  if (action === "page") {
    const res = await fetch(`${origin}/`, { headers: cookie ? { cookie } : {} });
    const html = await res.text();
    check(res.ok && /<html/i.test(html), `page web : HTTP ${res.status}`);
    return `page web servie (${html.length} octets)`;
  }
  const neo = await connect(origin, process.env.NEO_LOGIN ?? "trial@example.com", { approve: ["tool", "leave", "left", "delegate"].includes(action), header: process.env.NEO_IDENTITY_HEADER, cookie });
  try {
    const spoken = async (id) => JSON.stringify((await neo.rest(`/api/sessions/${id}/messages`)).messages);
    if (action === "agent") {
      await neo.call("profiles.create", { name: titles[0] });
      return `agent « ${titles[0]} » créé`;
    }
    if (action === "say") {
      const { stored } = await neo.conversation(["hello"], { title: titles[0], profile });
      check((await spoken(stored)).includes(REPLY), "la réponse du modèle n'est pas dans la conversation");
      return `conversation « ${titles[0]} » : réponse reçue et gardée`;
    }
    if (action === "tool") {
      // 6 fois 7 : la réponse n'est nulle part dans la question.
      const { stored } = await neo.conversation(["run: echo neo-$((6*7))-$(id -u)"], { title: titles[0], profile });
      const said = await spoken(stored);
      const uid = /neo-42-(\d+)/.exec(said)?.[1];
      check(uid, `la commande n'a pas rendu ce qui était attendu : ${said.slice(-600)}`);
      check(!process.env.NEO_TOOLS_UID || uid === process.env.NEO_TOOLS_UID, `la commande tourne sous l'uid ${uid}, pas ${process.env.NEO_TOOLS_UID}`);
      return `commande approuvée, lancée sous l'uid ${uid}`;
    }
    if (action === "leave" || action === "left") {
      // Comme plus haut, la réponse n'est nulle part dans la question.
      const run = action === "leave" ? "echo file-$((6*7)) > trial-left.txt && cat trial-left.txt" : "cat trial-left.txt";
      const { stored } = await neo.conversation([`run: ${run}`], { title: titles[0], profile });
      const said = await spoken(stored);
      check(said.includes("file-42"), `le fichier n'est pas dans l'espace de travail : ${said.slice(-600)}`);
      return action === "leave" ? "fichier écrit dans l'espace de travail" : "fichier retrouvé dans l'espace de travail";
    }
    if (action === "delegate") {
      const { live, stored } = await neo.conversation(["delegate: cat /etc/hostname && echo child-$((6*7)) > trial-child.txt"], { title: titles[0], profile });
      let pod;
      for (let i = 0; i < 120 && !pod; i++) {
        pod = /neo-agent-[0-9a-f]{16}/.exec(await spoken(stored))?.[0];
        if (!pod) await new Promise((r) => setTimeout(r, 1000));
      }
      check(pod, `le sous-agent n'a pas travaillé dans son pod : ${(await spoken(stored)).slice(-600)}`);
      const done = neo.turnEnd(live);
      await neo.call("prompt.submit", { session_id: live, text: "run: hostname; cat trial-child.txt" });
      await done;
      check((await spoken(stored)).includes("child-42"), `son fichier n'est pas dans la conversation : ${(await spoken(stored)).slice(-600)}`);
      return `le sous-agent a travaillé dans ${pod}, son fichier est dans la conversation`;
    }
    if (action === "kept") {
      const { sessions } = await neo.rest("/api/sessions?limit=100");
      for (const title of titles) {
        const s = sessions.find((s) => s.title === title);
        check(s, `conversation « ${title} » absente (${sessions.map((s) => s.title).join(", ") || "aucune"})`);
        check((await spoken(s.id)).length > 20, `conversation « ${title} » vide`);
      }
      return `${titles.length} conversation(s) retrouvée(s)`;
    }
    throw new Error(`action inconnue : ${action}`);
  } finally {
    neo.close();
  }
}

main().then(
  (m) => (console.log(m), process.exit(0)),
  (e) => (console.error(`talk.mjs ${action} : ${e.message}`), process.exit(1)),
);
