// Le Studio pour les captures : un diagramme réel dans la base du serveur jetable, et le vrai draw.io.
//
// draw.io n'est PAS dans le dépôt (il se télécharge à l'installation, voir docs/web/studio.md). Pour ces captures, pointez
// `NEO_DRAWIO_DIR` sur un dossier `webapp` de draw.io (par exemple le paquet npm `cryptpad-diagram`, déballé :
// `package/src/main/webapp`) : il est relié sous `<données>/studio/drawio/`. Sans cette variable, les captures du
// Studio sont sautées et leurs entrées du manifeste restent telles quelles.

import { execFileSync } from "node:child_process";
import { mkdir, symlink, writeFile } from "node:fs/promises";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

export const DRAWIO_ENV = "NEO_DRAWIO_DIR";
export const DIAGRAM_ID = "art_3d6f0a9c41b25e87";

const cell = (id, label, x, y, style) =>
  `<mxCell id="${id}" value="${label}" style="${style}" vertex="1" parent="1"><mxGeometry x="${x}" y="${y}" width="150" height="60" as="geometry"/></mxCell>`;
const edge = (id, a, b) =>
  `<mxCell id="${id}" style="edgeStyle=orthogonalEdgeStyle;rounded=1;endArrow=block;" edge="1" parent="1" source="${a}" target="${b}"><mxGeometry relative="1" as="geometry"/></mxCell>`;
const BOX = "rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;";
const AGENT = "rounded=1;whiteSpace=wrap;html=1;fillColor=#ffe6cc;strokeColor=#d79b00;fontStyle=1;";

export const DIAGRAM = `<mxfile><diagram id="flow" name="Parcours d'une requête"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>${[
  cell("2", "Message de la personne", 40, 60, BOX),
  cell("3", "Neo (agent)", 280, 60, AGENT),
  cell("4", "Outils et serveurs MCP", 520, 20, BOX),
  cell("5", "Artefact versionné", 520, 110, BOX),
  edge("6", "2", "3"),
  edge("7", "3", "4"),
  edge("8", "3", "5"),
].join("")}</root></mxGraphModel></diagram></mxfile>`;

/** Hook `before` d'une capture : relie draw.io, insère le diagramme. */
export function realDiagram() {
  return async ({ stack }) => {
    const src = process.env[DRAWIO_ENV];
    const base = path.join(stack.home, "studio/drawio");
    await mkdir(base, { recursive: true });
    await symlink(path.resolve(src), path.join(base, "29.6.7")).catch(() => undefined);
    await writeFile(path.join(base, "current"), "29.6.7");
    execFileSync("python3", ["-I", "-c", `
import sqlite3,sys
c=sqlite3.connect(sys.argv[1]); n=sys.argv[4] and int(sys.argv[4])
c.execute("DELETE FROM artifact_versions WHERE artifact_id=?",(sys.argv[2],)); c.execute("DELETE FROM artifacts WHERE id=?",(sys.argv[2],))
c.execute("INSERT INTO artifacts (id,profile,owner,session_id,title,kind,language,version,size,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",(sys.argv[2],'default',None,None,'Parcours d\\'une requête','diagram','',1,len(sys.argv[3]),n,n))
c.execute("INSERT INTO artifact_versions (artifact_id,version,content,note,author,created_at) VALUES (?,?,?,?,?,?)",(sys.argv[2],1,sys.argv[3],'','agent',n))
c.commit()`, path.join(stack.home, "neo.db"), DIAGRAM_ID, DIAGRAM, String(Date.now() - 20 * 60_000)]);
  };
}

export const MARKDOWN_ID = "art_8e21b7c0d94a6f53";
const NOTES = `# Compte rendu de la réunion produit

**Date :** 12 décembre · **Présents :** Léa, Karim, Inès

## Décisions

- Le Studio s'ouvre dans l'onglet **Studio** d'un artefact.
- Les corrections de la personne deviennent une version « vous ».
- L'agent relit toujours la dernière version avant de la modifier.

## À faire

1. Valider les droits de modification en mode entreprise.
2. Tester sur téléphone.

> Un document que l'on corrige à la main reste le livrable de l'agent.
`;

/** Hook \`before\` : un document Markdown réel dans la base du serveur jetable. */
export function realMarkdown() {
  return async ({ stack }) => {
    execFileSync("python3", ["-I", "-c", `
import sqlite3,sys
c=sqlite3.connect(sys.argv[1]); n=int(sys.argv[4])
c.execute("DELETE FROM artifact_versions WHERE artifact_id=?",(sys.argv[2],)); c.execute("DELETE FROM artifacts WHERE id=?",(sys.argv[2],))
c.execute("INSERT INTO artifacts (id,profile,owner,session_id,title,kind,language,version,size,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",(sys.argv[2],'default',None,None,'Compte rendu de la réunion produit','markdown','',1,len(sys.argv[3]),n,n))
c.execute("INSERT INTO artifact_versions (artifact_id,version,content,note,author,created_at) VALUES (?,?,?,?,?,?)",(sys.argv[2],1,sys.argv[3],'','agent',n))
c.commit()`, path.join(stack.home, "neo.db"), MARKDOWN_ID, NOTES, String(Date.now() - 45 * 60_000)]);
  };
}

// --- Mermaid et Excalidraw : paquets npm, installés par la vraie CLI depuis des archives locales -----------

export const NPM_ENV = "NEO_NPM_DIR";
export const MERMAID_ID = "art_5b90c2e7a1d64f38";
export const EXCALIDRAW_ID = "art_c47e1a85d20b9f63";

const MERMAID = `sequenceDiagram
  actor P as Personne
  participant N as Neo
  participant S as Studio
  P->>N: « fais-moi un schéma du flux »
  N->>S: artefact Mermaid (v1)
  S-->>P: rendu en direct
  P->>S: corrige un libellé
  S->>N: version « vous » (v2)
  N->>S: relit avant de modifier
`;

const el = (type, id, x, y, w, h, extra = {}) => ({
  type, id, x, y, width: w, height: h, angle: 0, strokeColor: "#e8590c", backgroundColor: "transparent", fillStyle: "hachure",
  strokeWidth: 2, strokeStyle: "solid", roughness: 1, opacity: 100, groupIds: [], frameId: null, roundness: { type: 3 }, seed: x * 7 + y, version: 1,
  versionNonce: 1, isDeleted: false, boundElements: null, updated: 1, link: null, locked: false, ...extra,
});
const text = (id, x, y, s, size = 22) => el("text", id, x, y, s.length * size * 0.55, size * 1.25, {
  text: s, fontSize: size, fontFamily: 1, textAlign: "left", verticalAlign: "top", baseline: size, containerId: null, originalText: s, lineHeight: 1.25, strokeColor: "#1e1e1e", roundness: null,
});
const arrow = (id, x, y, dx, dy) => el("arrow", id, x, y, Math.abs(dx), Math.abs(dy), {
  points: [[0, 0], [dx, dy]], lastCommittedPoint: null, startBinding: null, endBinding: null, startArrowhead: null, endArrowhead: "arrow", strokeColor: "#1e1e1e", roundness: { type: 2 },
});
export const SCENE = JSON.stringify({
  type: "excalidraw", version: 2, source: "neo",
  elements: [
    el("rectangle", "r1", 60, 90, 190, 90, { backgroundColor: "#ffd8a8" }), text("t1", 88, 120, "Idée"),
    el("rectangle", "r2", 340, 90, 190, 90, { backgroundColor: "#a5d8ff", strokeColor: "#1971c2" }), text("t2", 368, 120, "Agent"),
    el("ellipse", "r3", 620, 80, 190, 110, { backgroundColor: "#b2f2bb", strokeColor: "#2f9e44" }), text("t3", 668, 122, "Livrable"),
    arrow("a1", 255, 135, 80, 0), arrow("a2", 535, 135, 80, 0),
    text("t4", 120, 260, "à la main, dans le Studio", 28),
  ],
  appState: { viewBackgroundColor: "#ffffff" }, files: {},
});

function insert(stack, id, title, kind, content, ageMin) {
  execFileSync("python3", ["-I", "-c", `
import sqlite3,sys
c=sqlite3.connect(sys.argv[1]); n=int(sys.argv[7])
c.execute("DELETE FROM artifact_versions WHERE artifact_id=?",(sys.argv[2],)); c.execute("DELETE FROM artifacts WHERE id=?",(sys.argv[2],))
c.execute("INSERT INTO artifacts (id,profile,owner,session_id,title,kind,language,version,size,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",(sys.argv[2],'default',None,None,sys.argv[3],sys.argv[4],'',1,len(sys.argv[5]),n,n))
c.execute("INSERT INTO artifact_versions (artifact_id,version,content,note,author,created_at) VALUES (?,?,?,?,?,?)",(sys.argv[2],1,sys.argv[5],'','agent',n))
c.commit()`, path.join(stack.home, "neo.db"), id, title, kind, content, "", String(Date.now() - ageMin * 60_000)]);
}

function installNpm(stack, editor) {
  const bin = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../../target/debug/neo");
  execFileSync(bin, ["studio", "install", editor, "--from", path.resolve(process.env[NPM_ENV])], { env: { ...process.env, NEO_HOME: stack.home, HOME: stack.home }, stdio: "ignore" });
}

/** Hook `before` : Mermaid installé, un diagramme réel dans la base. */
export function realMermaid() {
  return async ({ stack }) => {
    installNpm(stack, "mermaid");
    insert(stack, MERMAID_ID, "Dialogue personne, agent et Studio", "mermaid", MERMAID, 30);
  };
}

/** Hook `before` : Excalidraw installé, un dessin réel dans la base. */
export function realExcalidraw() {
  return async ({ stack }) => {
    installNpm(stack, "excalidraw");
    insert(stack, EXCALIDRAW_ID, "Du brouillon au livrable", "excalidraw", SCENE, 15);
  };
}

// --- Image : un artefact image dont le fichier est servi par une route de démonstration ------------------

export const IMAGE_ID = "art_e83a5c1b07d24f96";
let demoImage = null;
const imageBytes = () => {
  if (!demoImage) {
    const out = path.join(mkdtempSync(path.join(tmpdir(), "neo-shot-")), "photo.png");
    execFileSync("ffmpeg", ["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=960x640:rate=1:duration=1", "-frames:v", "1", out]);
    demoImage = readFileSync(out);
  }
  return demoImage;
};

/** Hook `before` : un artefact image réel dans la base ; son fichier de l'espace de travail est une route de démonstration. */
export function realImage() {
  return async ({ stack, context }) => {
    insert(stack, IMAGE_ID, "Maquette de la page d'accueil", "image", "/workspace/demo-session/images/maquette.png", 25);
    await context.route(/\/api\/fs\/download\?/, (route) => route.fulfill({ status: 200, contentType: "image/png", body: imageBytes() }));
  };
}

export const VIDEO_ID = "art_f1d30c0a7b2e4d58";
let demoVideo = null;
const videoBytes = () => {
  if (!demoVideo) {
    const out = path.join(mkdtempSync(path.join(tmpdir(), "neo-shot-")), "clip.webm");
    execFileSync("ffmpeg", ["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=12:duration=12", "-c:v", "libvpx", "-b:v", "1M", out]);
    demoVideo = readFileSync(out);
  }
  return demoVideo;
};

/** Hook `before` : un artefact vidéo réel dans la base. La démo n'a pas ffmpeg : on l'annonce installé (rien n'est calculé). */
export function realVideo() {
  return async ({ stack, context }) => {
    insert(stack, VIDEO_ID, "Présentation du produit", "video", "/workspace/demo-session/videos/presentation.webm", 20);
    await context.route(/\/api\/fs\/download\?/, (route) => route.fulfill({ status: 200, contentType: "video/webm", body: videoBytes() }));
    await context.route(/\/api\/studio$/, async (route) => {
      const r = await route.fetch();
      const json = await r.json();
      await route.fulfill({ response: r, json: { ...json, ffmpeg: { ...json.ffmpeg, installed: json.ffmpeg.wanted } } });
    });
  };
}
