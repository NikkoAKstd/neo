// The sign-in page and the account page of neo-gate. No library: what it does is asked of the browser
// (navigator.credentials) and sent to /_gate/api. Text goes in as text, never as HTML.
"use strict";

const FR = {
  "Sign in": "Se connecter",
  "Use your passkey: fingerprint, face, PIN or security key.": "Avec votre clé d'accès : empreinte, visage, code ou clé de sécurité.",
  "Sign in with a passkey": "Se connecter avec une clé d'accès",
  "Lost your passkey? Ask an administrator for a new link.": "Clé d'accès perdue ? Demandez un nouveau lien à un administrateur.",
  "Welcome to neo": "Bienvenue dans neo",
  "Nobody has an account here yet. To create the first one, enter the code shown in the logs of the server:": "Personne n'a encore de compte ici. Pour créer le premier, entrez le code affiché dans les journaux du serveur :",
  "Code": "Code",
  "Continue": "Continuer",
  "Create the first account": "Créer le premier compte",
  "It will be an administrator: it changes the settings and invites the others.": "Ce sera un administrateur : il change les réglages et invite les autres.",
  "Your name": "Votre nom",
  "Lowercase letters, digits, dots and dashes.": "Lettres minuscules sans accent, chiffres, points et tirets.",
  "Create my passkey": "Créer ma clé d'accès",
  "Hello {0}": "Bonjour {0}",
  "You are invited to this neo. Create a passkey: it replaces a password, and stays on your device or in your password manager.": "Vous êtes invité sur ce neo. Créez une clé d'accès : elle remplace le mot de passe, et reste sur votre appareil ou dans votre gestionnaire de mots de passe.",
  "This link adds a passkey to your account. Then remove the one you lost, from your account page.": "Ce lien ajoute une clé d'accès à votre compte. Supprimez ensuite celle que vous avez perdue, depuis la page de votre compte.",
  "Your account": "Votre compte",
  "Open neo": "Ouvrir neo",
  "Sign out": "Se déconnecter",
  "Passkeys": "Clés d'accès",
  "With only one, losing it locks you out. Add a second one, on another device.": "Avec une seule, la perdre vous enferme dehors. Ajoutez-en une deuxième, sur un autre appareil.",
  "Add a passkey": "Ajouter une clé d'accès",
  "Remove": "Supprimer",
  "Sessions": "Sessions",
  "Close": "Fermer",
  "Close all the others": "Fermer toutes les autres",
  "this one": "celle-ci",
  "unknown device": "appareil inconnu",
  "used {0}": "utilisée le {0}",
  "People": "Personnes",
  "administrator": "administrateur",
  "member": "membre",
  "{0} passkey(s)": "{0} clé(s) d'accès",
  "New link": "Nouveau lien",
  "Invitations": "Invitations",
  "until {0}": "jusqu'au {0}",
  "Cancel": "Annuler",
  "Name": "Nom",
  "Administrator": "Administrateur",
  "Invite": "Inviter",
  "Send this link to {0}. It works once, for 24 hours, and is not shown again:": "Envoyez ce lien à {0}. Il marche une fois, pendant 24 heures, et ne sera plus affiché :",
  "Remove {0}? Their conversations stay on the server, and come back to whoever is invited under the same name.": "Supprimer {0} ? Ses conversations restent sur le serveur, et reviennent à qui sera invité sous le même nom.",
  "Remove this passkey? The sessions it opened are closed.": "Supprimer cette clé d'accès ? Les sessions qu'elle a ouvertes sont fermées.",
  "This browser has no passkeys. Update it, or use another one.": "Ce navigateur n'a pas de clés d'accès. Mettez-le à jour, ou prenez-en un autre.",
  "bad-code": "Ce code ne marche pas : il a déjà servi, ou il a plus de 24 heures.",
  "bad-name": "Ce nom n'est pas accepté : lettres minuscules sans accent, chiffres, points et tirets, 32 au plus.",
  "name-taken": "Quelqu'un a déjà ce nom.",
  "expired": "Trop de temps a passé. Recommencez.",
  "refused": "Cette clé d'accès n'est pas acceptée ici.",
  "slow-down": "Trop d'essais. Attendez une minute.",
  "last-passkey": "C'est votre dernière clé d'accès : ajoutez-en une autre avant.",
  "last-admin": "C'est le dernier administrateur : invitez-en un autre avant.",
  "passkey-known": "Cette clé d'accès est déjà enregistrée.",
  "cancelled": "Rien n'a été fait : la demande a été annulée, ou a expiré.",
  "failed": "Le serveur n'a pas répondu comme prévu. Réessayez.",
};
const EN = {
  "bad-code": "This code does not work: it was already used, or it is more than 24 hours old.",
  "bad-name": "This name is not accepted: lowercase letters, digits, dots and dashes, 32 at most.",
  "name-taken": "Someone already has this name.",
  "expired": "Too much time went by. Try again.",
  "refused": "This passkey is not accepted here.",
  "slow-down": "Too many attempts. Wait a minute.",
  "last-passkey": "This is your last passkey: add another one first.",
  "last-admin": "This is the last administrator: invite another one first.",
  "passkey-known": "This passkey is already registered.",
  "cancelled": "Nothing was done: the request was cancelled, or timed out.",
  "failed": "The server did not answer as expected. Try again.",
};
const french = (navigator.language || "").toLowerCase().startsWith("fr");
document.documentElement.lang = french ? "fr" : "en";
const tr = (key, ...args) => args.reduce((s, a, i) => s.replace(`{${i}}`, a), (french ? FR : EN)[key] ?? key);
const day = (s) => new Date(s * 1000).toLocaleString(french ? "fr" : "en", { dateStyle: "medium", timeStyle: "short" });

const main = document.getElementById("main");
/** el("p", { class: "soft" }, "text", child…) */
function el(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else if (v === true) e.setAttribute(k, "");
    else if (v !== false && v != null) e.setAttribute(k, v);
  }
  e.append(...children.filter((c) => c != null));
  return e;
}
const problem = el("p", { class: "bad", role: "alert" });
function show(wide, ...children) {
  main.className = wide ? "wide" : "";
  problem.textContent = "";
  main.replaceChildren(...children.filter((c) => c != null));
}

class Refused extends Error {}
async function api(path, body) {
  const res = await fetch(`/_gate/api/${path}`, body === undefined ? {} : { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  const json = await res.json().catch(() => ({}));
  if (!res.ok) throw new Refused(json.error ?? "failed");
  return json;
}

const bytes = (s) => Uint8Array.from(atob(s.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));
const text = (b) => btoa(String.fromCharCode(...new Uint8Array(b))).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");

async function register(body) {
  const { flow, publicKey: k } = await api("register/start", body);
  const made = await navigator.credentials.create({
    publicKey: { ...k, challenge: bytes(k.challenge), user: { ...k.user, id: bytes(k.user.id) }, excludeCredentials: k.excludeCredentials.map((c) => ({ ...c, id: bytes(c.id) })) },
  });
  await api("register/finish", { flow, clientDataJSON: text(made.response.clientDataJSON), attestationObject: text(made.response.attestationObject) });
}
async function signIn() {
  const { flow, publicKey: k } = await api("login/start", {});
  const { rawId, response: r } = await navigator.credentials.get({ publicKey: { ...k, challenge: bytes(k.challenge) } });
  await api("login/finish", {
    flow, id: text(rawId), clientDataJSON: text(r.clientDataJSON), authenticatorData: text(r.authenticatorData), signature: text(r.signature),
    userHandle: r.userHandle && text(r.userHandle),
  });
}

/** Runs `f` from a button, and says what went wrong. `again`: the server wants the passkey first, then the same thing. */
const act = (f) => async (event) => {
  event.preventDefault();
  const button = event.submitter ?? event.currentTarget;
  button.disabled = true;
  problem.textContent = "";
  try {
    try {
      await f();
    } catch (e) {
      if (!(e instanceof Refused) || e.message !== "again") throw e;
      await signIn();
      await f();
    }
  } catch (e) {
    if (e instanceof Refused && e.message === "sign-in") return void start();
    const why = e instanceof Refused ? e.message : e.name === "InvalidStateError" ? "passkey-known" : e instanceof DOMException ? "cancelled" : "failed";
    const said = tr(why);
    problem.textContent = said === why ? tr("failed") : said;
    problem.scrollIntoView({ block: "nearest" });
  } finally {
    button.disabled = false;
  }
};

/** Where the person was going, on this site only. */
function next() {
  const wanted = new URLSearchParams(location.search).get("next");
  try {
    const url = new URL(wanted ?? "/", location.origin);
    if (url.origin === location.origin) return url.href;
  } catch { /* not an address */ }
  return `${location.origin}/`;
}

const nameField = () => el("input", { type: "text", id: "name", autocomplete: "username", autocapitalize: "none", spellcheck: "false", maxlength: "32", required: true, pattern: "[a-z0-9][a-z0-9._\\-]*", "aria-describedby": "name-help" });

function signInPage() {
  show(false,
    el("h1", {}, "neo"),
    el("p", {}, tr("Use your passkey: fingerprint, face, PIN or security key.")),
    problem,
    el("button", { onclick: act(async () => (await signIn(), location.replace(next()))) }, tr("Sign in with a passkey")),
    el("p", { class: "soft help" }, tr("Lost your passkey? Ask an administrator for a new link.")));
}

function codePage() {
  const input = el("input", { type: "text", id: "code", autocomplete: "off", autocapitalize: "characters", spellcheck: "false", required: true });
  show(false,
    el("h1", {}, tr("Welcome to neo")),
    el("p", {}, tr("Nobody has an account here yet. To create the first one, enter the code shown in the logs of the server:")),
    el("p", { class: "link" }, "docker compose logs gate"),
    problem,
    // The whole address may be pasted too.
    el("form", { onsubmit: act(() => joinPage(input.value.split("code=").pop().trim())) }, el("label", { for: "code" }, tr("Code")), input, el("button", {}, tr("Continue"))));
}

async function joinPage(code) {
  const { kind, name } = await api("code", { code });
  const field = kind === "first" ? nameField() : null;
  const join = async () => {
    await register({ code, name: field?.value });
    history.replaceState(null, "", "/_gate/");
    await accountPage();
  };
  show(false,
    el("h1", {}, kind === "first" ? tr("Create the first account") : tr("Hello {0}", name)),
    el("p", {}, tr(kind === "first" ? "It will be an administrator: it changes the settings and invites the others."
      : kind === "new" ? "You are invited to this neo. Create a passkey: it replaces a password, and stays on your device or in your password manager."
      : "This link adds a passkey to your account. Then remove the one you lost, from your account page.")),
    problem,
    el("form", { onsubmit: act(join) },
      field && el("label", { for: "name" }, tr("Your name")), field,
      field && el("p", { class: "soft", id: "name-help" }, tr("Lowercase letters, digits, dots and dashes.")),
      el("button", {}, tr("Create my passkey"))));
}

async function accountPage() {
  const a = await api("account");
  const done = (f) => act(async () => (await f(), await accountPage()));
  const line = (title, details, ...buttons) => el("li", {}, el("span", {}, title, el("span", { class: "soft" }, details)), el("span", { class: "row" }, ...buttons));
  const device = (r) => (r.name === "?" ? tr("unknown device") : r.name);
  const quiet = (label, onclick) => el("button", { class: "quiet", type: "button", onclick }, label);
  const when = (r) => [r.current && tr("this one"), tr("used {0}", day(r.used))].filter(Boolean).join(" · ");
  const parts = [
    el("h1", {}, tr("Your account")),
    el("p", {}, `${a.name} (${tr(a.admin ? "administrator" : "member")})`),
    problem,
    el("p", { class: "row" },
      el("button", { onclick: () => location.assign(next()) }, tr("Open neo")),
      quiet(tr("Sign out"), act(async () => (await api("logout", {}), await start())))),
    el("h2", {}, tr("Passkeys")),
    a.passkeys.length === 1 ? el("p", { class: "soft" }, tr("With only one, losing it locks you out. Add a second one, on another device.")) : null,
    el("ul", {}, ...a.passkeys.map((k) => line(device(k), when(k),
      a.passkeys.length > 1 ? quiet(tr("Remove"), done(async () => confirm(tr("Remove this passkey? The sessions it opened are closed.")) && api("passkeys/remove", { id: k.id }))) : null))),
    quiet(tr("Add a passkey"), done(() => register({}))),
    el("h2", {}, tr("Sessions")),
    el("ul", {}, ...a.sessions.map((s) => line(device(s), when(s), s.current ? null : quiet(tr("Close"), done(() => api("sessions/revoke", { id: s.id })))))),
    a.sessions.length > 1 ? quiet(tr("Close all the others"), done(() => api("sessions/revoke", {}))) : null,
  ];
  if (a.admin) {
    const link = el("p", { class: "link", hidden: true });
    const said = el("p", { hidden: true });
    const give = (name, path, body) => act(async () => {
      const r = await api(path, body());
      said.textContent = tr("Send this link to {0}. It works once, for 24 hours, and is not shown again:", name());
      link.textContent = r.link;
      said.hidden = link.hidden = false;
      said.scrollIntoView({ block: "nearest" });
    });
    const name = nameField();
    name.removeAttribute("aria-describedby");
    name.setAttribute("autocomplete", "off");
    const boss = el("input", { type: "checkbox" });
    parts.push(
      el("h2", {}, tr("People")),
      el("ul", {}, ...a.people.map((p) => line(p.name, `${tr(p.admin ? "administrator" : "member")} · ${tr("{0} passkey(s)", p.passkeys)}`,
        quiet(tr("New link"), give(() => p.name, "people/link", () => ({ name: p.name }))),
        p.name === a.name ? null : quiet(tr("Remove"), done(async () => confirm(tr("Remove {0}? Their conversations stay on the server, and come back to whoever is invited under the same name.", p.name)) && api("people/remove", { name: p.name })))))),
      a.invites.length ? el("h2", {}, tr("Invitations")) : null,
      a.invites.length ? el("ul", {}, ...a.invites.map((i) => line(i.name, tr("until {0}", day(i.expires)), quiet(tr("Cancel"), done(() => api("invites/revoke", { id: i.id })))))) : null,
      el("form", { onsubmit: give(() => name.value, "people/invite", () => ({ name: name.value, admin: boss.checked })) },
        el("label", { for: "name" }, tr("Name")),
        el("div", { class: "row" }, name, el("label", {}, boss, tr("Administrator")), el("button", {}, tr("Invite")))),
      said, link);
  }
  show(true, ...parts);
}

async function start() {
  if (!window.PublicKeyCredential) return show(false, el("h1", {}, "neo"), el("p", {}, tr("This browser has no passkeys. Update it, or use another one.")));
  const code = new URLSearchParams(location.hash.slice(1)).get("code");
  try {
    const s = await api("state");
    if (code) {
      try {
        return await joinPage(code);
      } catch (e) {
        history.replaceState(null, "", "/_gate/");
        if (s.me) await accountPage();
        else if (s.empty) codePage();
        else signInPage();
        problem.textContent = tr(e instanceof Refused ? e.message : "failed");
        return;
      }
    }
    // Signed in meanwhile, in another tab: straight to where they were going.
    if (s.me && new URLSearchParams(location.search).has("next")) return location.replace(next());
    if (s.me) return await accountPage();
    if (s.empty) return codePage();
    signInPage();
  } catch {
    show(false, el("h1", {}, "neo"), problem);
    problem.textContent = tr("failed");
  }
}
addEventListener("hashchange", () => void start());
void start();
