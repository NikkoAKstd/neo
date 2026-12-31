import { codeText } from "./code";
import { intlLocale, tr } from "./i18n";

/** « 1.2 s » avec la décimale de la langue. */
const seconds = (t: string) => t.replace(/\d+\.\d+/, (n) => new Intl.NumberFormat(intlLocale()).format(Number(n)));

/** Les constats du Docteur, que le serveur écrit en anglais ; un texte inconnu s'affiche tel quel. */
export function doctorText(t: string): string {
  const fixed: Record<string, string> = {
    "config.yaml loads and validates": tr("config.yaml se charge et est valide"),
    "database: integrity and full-text index": tr("base de données : intégrité et index de recherche"),
    "the default model is not declared": tr("le modèle par défaut n'est pas déclaré"),
    "config.yaml has providers or models that are not in force yet": tr("config.yaml contient des fournisseurs ou des modèles pas encore appliqués"),
    "the tool daemon answers": tr("le démon d'outils répond"),
    "tools are on but the tool daemon is not reachable (new sessions have no tools)": tr("les outils sont activés mais le démon d'outils ne répond pas (les nouvelles conversations n'ont pas d'outils)"),
    "tools are off (tools.enabled): the agent has no file or shell tools": tr("les outils sont éteints (tools.enabled) : l'agent ne peut ni lire de fichiers ni lancer de commandes"),
    "the code mode can work on a repository": tr("le mode Code peut travailler sur un dépôt"),
    "skills folder present": tr("dossier des skills présent"),
    "no skills folder yet": tr("pas encore de dossier des skills"),
    "backup is configured but git is not installed": tr("la sauvegarde est configurée mais git n'est pas installé"),
    "backup token variable (backup.token_env) is not set": tr("la variable du jeton de sauvegarde (backup.token_env) n'est pas définie"),
    "backup is configured": tr("sauvegarde configurée"),
    "package registries: credentials present": tr("registres de paquets : identifiants présents"),
    "skills folder created": tr("dossier des skills créé"),
    "full-text index rebuilt": tr("index de recherche reconstruit"),
    "providers and models reloaded": tr("fournisseurs et modèles rechargés"),
  };
  if (fixed[t]) return fixed[t];
  const forms: Array<[RegExp, (a: string, b: string, c: string) => string]> = [
    [/^(.+): every declared model is listed \((\d+)\)$/, (a, b) => tr("{0} : tous les modèles déclarés existent ({1})", a, b)],
    [/^(.+): (\S+) no longer lists (\S+); closest: (\S+)$/, (a, b, c) => tr("{0} : {1} n'est plus proposé par {2}. Le plus proche : {3}", a, c, b, /closest: (\S+)$/.exec(t)?.[1] ?? "")],
    [/^(.+): (\S+) no longer lists (\S+)$/, (a, b, c) => tr("{0} : {1} n'est plus proposé par {2}", a, c, b)],
    [/^(.+): publishes no model list, not checked$/, (a) => tr("{0} : ne publie pas de liste, non vérifié", a)],
    [/^(.+): key present$/, (a) => tr("{0} : clé présente", a)],
    [/^(.+): needs no key$/, (a) => tr("{0} : pas besoin de clé", a)],
    [/^(.+): its key is not set/, (a) => tr("{0} : clé absente (Réglages › Configuration, ou .env)", a)],
    [/^(.+): command (.+) found$/, (a, b) => tr("{0} : commande {1} trouvée", a, b)],
    [/^(.+): command (.+) not found on PATH$/, (a, b) => tr("{0} : commande {1} introuvable sur le serveur", a, b)],
    [/^scanned PDF pages are read here \((.+)\)$/, (a) => tr("pages scannées des PDF : lues ici ({0})", a)],
    [/^scanned PDF pages are not read: install on the machine of the tools: (.+)$/, (a) => tr("pages scannées des PDF : non lues, installez {0}", a)],
    [/^scanned PDF pages are not read: (.*)$/, (a) => tr("pages scannées des PDF : non lues ({0})", a)],
    [/^code mode: (.*)$/, (a) => tr("mode Code : {0}", codeText(a))],
    // L'essai réel des comptes : le nom, puis ce qui a été vu.
    [/^voice: says a sentence and understands it \((.+)\)$/, (a) => tr("voix : dit une phrase et la comprend ({0})", seconds(a))],
    [/^voice: said "(.+)", heard "(.*)"$/, (a, b) => tr("voix : a dit « {0} », a entendu « {1} »", a, b)],
    [/^voice: (.+) speaks \((.+)\); no model listens$/, (a, b) => tr("voix : {0} parle ({1}) ; aucun modèle n'écoute", a, seconds(b))],
    [/^voice: (.+) listens \((.+)\); no model speaks$/, (a, b) => tr("voix : {0} écoute ({1}) ; aucun modèle ne parle", a, seconds(b))],
    [/^voice: (.*)$/, (a) => tr("voix : {0}", a)],
    [/^(.+): answers and calls tools \((.+)\)$/, (a, b) => tr("{0} : répond et appelle les outils ({1})", a, seconds(b))],
    [/^(.+): answers, but did not call the tool it was asked to \((.+)\)$/, (a, b) => tr("{0} : répond, mais n'a pas appelé l'outil demandé ({1})", a, seconds(b))],
    [/^(.+): signed in as (.+), repositories: (\d+)$/, (a, b, c) => tr("{0} : connecté en tant que {1}, dépôts : {2}", a, b, c)],
    [/^(.+): appointments in the next 7 days: (\d+)$/, (a, b) => tr("{0} : rendez-vous dans les 7 jours : {1}", a, b)],
    [/^(.+): unread messages since yesterday: (\d+)$/, (a, b) => tr("{0} : messages non lus depuis hier : {1}", a, b)],
    [/^(.+): no answer in (\d+) s$/, (a, b) => tr("{0} : pas de réponse en {1} s", a, b)],
    [/^(.+): the provider rejected the credentials(.*)$/, (a, b) => tr("{0} : clé refusée par le fournisseur{1}", a, b)],
    [/^last backup failed: (.*)$/, (a) => tr("la dernière sauvegarde a échoué : {0}", a)],
  ];
  for (const [re, f] of forms) {
    const m = re.exec(t);
    if (m) return f(m[1] ?? "", m[2] ?? "", m[3] ?? "");
  }
  return t;
}

/** Le solde d'un fournisseur et les fins d'un travail coupé, que le serveur écrit en anglais. */
export function serverSaid(t: string): string {
  const fixed: Record<string, () => string> = {
    "account credits": () => tr("crédits du compte"),
    "this key's limit": () => tr("limite de cette clé"),
    "including free credit": () => tr("dont crédit offert"),
    "account balance": () => tr("solde du compte"),
    "available balance": () => tr("solde disponible"),
    "the provider does not answer": () => tr("le provider ne répond pas"),
    "the provider cannot be reached": () => tr("le provider est injoignable"),
    "key refused, or not allowed to read the balance": () => tr("clé refusée ou sans droit de lire le solde"),
    "unreadable answer": () => tr("réponse illisible"),
    "answer too large": () => tr("réponse trop grande"),
    "no API key is set": () => tr("aucune clé d'API n'est renseignée"),
    "a variable of the provider's headers is missing": () => tr("une variable des en-têtes du provider manque"),
    "unexpected answer": () => tr("réponse inattendue"),
    "no balance API (external harness or Vertex)": () => tr("pas d'API de solde (harnais externe ou Vertex)"),
    "interrupted by a server restart": () => tr("interrompu par redémarrage"),
    "interrupted by a server shutdown": () => tr("interrompu par l'arrêt du serveur"),
    "interrupted by a user": () => tr("interrompu par un utilisateur"),
  };
  const status = /^the provider answers (.+)$/.exec(t);
  if (status) return tr("le provider répond {0}", status[1]!);
  return fixed[t]?.() ?? t;
}

/** Le libellé d'un correctif du Docteur (le serveur l'écrit en français). */
export function doctorFixLabel(t: string): string {
  const known: Record<string, string> = { "Reconstruire l'index": tr("Reconstruire l'index"), "Appliquer maintenant": tr("Appliquer maintenant"), "Créer le dossier": tr("Créer le dossier") };
  return known[t] ?? t;
}

/** Le nom d'un jeu d'outils, d'après son identifiant. */
export function toolsetLabel(name: string, label: string): string {
  const known: Record<string, string> = {
    web: tr("Recherche et lecture du web"),
    terminal: tr("Terminal et processus"),
    file: tr("Fichiers"),
    code_execution: tr("Exécution de code"),
    skills: tr("Skills"),
    memory: tr("Mémoire"),
    clarify: tr("Questions de précision"),
    delegation: tr("Délégation à des sous-agents"),
  };
  return known[name] ?? label;
}
