// Une clé d'accès sans navigateur, pour essayer la page de connexion de neo-gate (Node 22) : la clé est dans un fichier.
//
// Usage : node passkey.mjs create FICHIER LIEN [NOM]   suit un lien (premier compte, avec son NOM, ou invitation)
//         node passkey.mjs sign-in FICHIER             se connecte avec la clé du fichier
//         node passkey.mjs invite FICHIER NOM          se connecte, puis invite quelqu'un : affiche le lien
// Les deux premiers affichent le cookie de la session, que NEO_COOKIE donne à talk.mjs.
// NEO_ORIGIN : l'adresse de neo.
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const origin = process.env.NEO_ORIGIN ?? "https://localhost";
const [action, file, ...rest] = process.argv.slice(2);
const b64 = (b) => Buffer.from(b).toString("base64url");
const sha256 = (b) => createHash("sha256").update(b).digest();
let cookie;

async function api(path, body) {
  const res = await fetch(`${origin}/_gate/api/${path}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", origin, ...(cookie ? { cookie } : {}) },
    body: JSON.stringify(body),
  });
  const said = await res.text();
  if (!res.ok) throw new Error(`${path} : HTTP ${res.status} ${said}`);
  cookie = res.headers.getSetCookie()[0]?.split(";")[0] ?? cookie;
  return JSON.parse(said);
}

/** Présence et vérification de la personne (0x05), compteur à 0 comme une clé synchronisée. */
const data = (rp, flags) => Buffer.concat([sha256(rp), Buffer.from([flags, 0, 0, 0, 0])]);
const client = (type, challenge) => Buffer.from(JSON.stringify({ type, challenge, origin }));

async function create(link, name) {
  const code = link.split("#code=")[1];
  const { flow, publicKey: k } = await api("register/start", { code, name });
  const { publicKey, privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const { x, y } = publicKey.export({ format: "jwk" });
  const id = randomBytes(16);
  const cose = Buffer.concat([Buffer.from("a5010203262001215820", "hex"), Buffer.from(x, "base64url"), Buffer.from("225820", "hex"), Buffer.from(y, "base64url")]);
  const auth = Buffer.concat([data(k.rp.id, 0x45), Buffer.alloc(16), Buffer.from([0, id.length]), id, cose]);
  const attestation = Buffer.concat([Buffer.from([0xa3, 0x63]), Buffer.from("fmt"), Buffer.from([0x64]), Buffer.from("none"), Buffer.from([0x67]), Buffer.from("attStmt"), Buffer.from([0xa0, 0x68]), Buffer.from("authData"), Buffer.from([0x58, auth.length]), auth]);
  await api("register/finish", { flow, clientDataJSON: b64(client("webauthn.create", k.challenge)), attestationObject: b64(attestation) });
  writeFileSync(file, JSON.stringify({ id: b64(id), handle: k.user.id, key: privateKey.export({ type: "pkcs8", format: "pem" }) }), { mode: 0o600 });
}

async function signIn() {
  const kept = JSON.parse(readFileSync(file, "utf8"));
  const { flow, publicKey: k } = await api("login/start", {});
  const said = client("webauthn.get", k.challenge);
  const auth = data(k.rpId, 0x05);
  const signature = sign("sha256", Buffer.concat([auth, sha256(said)]), kept.key);
  await api("login/finish", { flow, id: kept.id, clientDataJSON: b64(said), authenticatorData: b64(auth), signature: b64(signature), userHandle: kept.handle });
}

async function main() {
  if (action === "create") return void (await create(...rest));
  await signIn();
  if (action === "invite") return (await api("people/invite", { name: rest[0] })).link;
  if (action !== "sign-in") throw new Error(`action inconnue : ${action}`);
}

main().then(
  (link) => console.log(link ?? cookie),
  (e) => (console.error(`passkey.mjs ${action} : ${e.message}`), process.exit(1)),
);
