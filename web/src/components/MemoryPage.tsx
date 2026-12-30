"use client";

import { agentName } from "@/lib/agentName";
import { tr, trn } from "@/lib/i18n";
import { useCallback, useEffect, useRef, useState } from "react";
import { consolidations, decideConsolidation, entriesOf, entryDiff, fileOfTarget, memoryProvider, readMemory, readSoul, runConsolidation, writeMemory, writeSoul, type Consolidation, type MemoryFile } from "@/lib/memory";
import { listProfiles, type ProfileInfo } from "@/lib/projects";
import { errorText } from "@/lib/rpc";
import { useConvState } from "@/lib/useConversation";
import { useNavParams } from "@/lib/urlSelection";
import { useUnsaved } from "@/lib/useUnsaved";
import { useDialogs } from "./Dialogs";
import { DocPanel } from "./Doc";
import { Err } from "./settings/common";
import { writeIfSame } from "@/lib/files";
import { Info } from "./Info";

type Tab = "MEMORY.md" | "USER.md" | "soul";
const TABS: Array<{ id: Tab; label: string; help: string }> = [
  { id: "MEMORY.md", label: tr("Mémoire"), help: tr("Notes que l'assistant garde sur son environnement et ses leçons. Une entrée par bloc, séparées par une ligne « § ».") },
  { id: "USER.md", label: tr("Profil utilisateur"), help: tr("Ce que l'assistant sait de vous : préférences, habitudes. Même format.") },
  { id: "soul", label: tr("Personnalité"), help: tr("La personnalité et les consignes permanentes de l'agent choisi.") },
];

/** Les entrées de mémoire sont du Markdown : `code` s'affiche en code, pas avec ses apostrophes inversées. */
function inlineCode(text: string) {
  return text.split(/(`[^`]+`)/g).map((part, i) => (part.startsWith("`") && part.endsWith("`") && part.length > 2 ? <code key={i}>{part.slice(1, -1)}</code> : part));
}

export function MemoryPage() {
  const st = useConvState();
  const [tab, setTab] = useState<Tab>("MEMORY.md");
  const [profiles, setProfiles] = useState<ProfileInfo[]>([]);
  const [profile, setProfile] = useState("default");
  const [text, setText] = useState("");
  const [saved, setSaved] = useState("");
  const [provider, setProvider] = useState("");
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const [cons, setCons] = useState<{ enabled: boolean; proposals: Consolidation[] }>({ enabled: false, proposals: [] });
  const [busy, setBusy] = useState(false);

  // Lien direct depuis Réglages > Profils : /memory/?tab=soul&profile=nom
  const show = (q: URLSearchParams) => {
    const t = q.get("tab");
    if (t === "soul" || t === "MEMORY.md" || t === "USER.md") setTab(t);
    const p = q.get("profile");
    if (p) setProfile(p);
  };
  useEffect(() => show(new URLSearchParams(window.location.search)), []);
  useNavParams(show);

  useEffect(() => {
    if (st.conn !== "open") return;
    listProfiles().then(setProfiles).catch(() => undefined);
    memoryProvider().then((m) => setProvider(m.active ?? "")).catch(() => undefined);
  }, [st.conn]);

  const asked = useRef("");
  // Le document affiché, et s'il est modifié : une reconnexion relit la page, jamais par-dessus une saisie en cours.
  const held = useRef({ doc: "", dirty: false });
  const load = useCallback(async () => {
    const mine = `${tab}:${profile}`;
    asked.current = mine;
    if (held.current.doc === mine && held.current.dirty) return;
    try {
      const t = tab === "soul" ? await readSoul(profile) : await readMemory(profile, tab as MemoryFile);
      // Un autre document a été demandé entre-temps : cette réponse n'est plus la bonne.
      if (asked.current !== mine) return;
      held.current.doc = mine;
      setText(t);
      setSaved(t);
      setErr("");
    } catch (e) {
      setErr(errorText(e));
    }
  }, [tab, profile]);

  useEffect(() => {
    if (st.conn === "open") void load();
  }, [st.conn, load]);

  const loadCons = useCallback(() => {
    consolidations().then(setCons).catch(() => undefined);
  }, []);
  useEffect(() => {
    if (st.conn === "open") loadCons();
  }, [st.conn, loadCons]);
  const proposal = tab === "soul" ? undefined : cons.proposals.find((c) => c.profile === profile && fileOfTarget(c.target) === tab);
  const decide = (c: Consolidation, decision: "approve" | "reject") => {
    setBusy(true);
    decideConsolidation(c, decision)
      .then(() => {
        setNote(decision === "approve" ? tr("Consolidation appliquée (l'ancien texte est sauvegardé).") : tr("Proposition écartée."));
        setErr("");
        loadCons();
        return load();
      })
      .catch((e) => {
        setErr(errorText(e));
        loadCons();
      })
      .finally(() => setBusy(false));
  };
  const reviewNow = () => {
    setBusy(true);
    runConsolidation()
      .then((r) => {
        setNote(r.error ? tr("Revue impossible : {0}.", r.error) : r.proposed > 0 ? tr("{0} proposition(s) à relire.", r.proposed) : tr("Rien à consolider pour l'instant."));
        loadCons();
      })
      .catch((e) => setErr(errorText(e)))
      .finally(() => setBusy(false));
  };

  const dirty = text !== saved;
  held.current.dirty = dirty;
  const { confirm, dialogs } = useDialogs();
  /** Quitter un document modifié se demande : le texte non enregistré serait perdu. */
  const leave = async (go: () => void) => {
    if (dirty && !(await confirm({ title: tr("Abandonner vos modifications ?"), help: tr("Ce document a des changements non enregistrés."), ok: tr("Abandonner"), danger: true }))) return;
    setNote("");
    go();
  };
  useUnsaved(dirty);
  const saving = useRef(false);
  /** Enregistre, sauf si l'agent a écrit dans ce document depuis sa lecture : là, on demande. */
  const save = async () => {
    if (!dirty || saving.current) return;
    saving.current = true;
    const mine = text;
    const doc = `${tab}:${profile}`;
    const write = () => (tab === "soul" ? writeSoul(profile, mine) : writeMemory(profile, tab as MemoryFile, mine));
    try {
      const same = await writeIfSame(() => (tab === "soul" ? readSoul(profile) : readMemory(profile, tab as MemoryFile)), saved, write);
      if (!same) {
        const replace = await confirm({
          title: tr("Ce document a changé entre-temps"),
          help: tr("L'assistant y a écrit entre-temps. Enregistrer remplace sa version par la vôtre."),
          ok: tr("Remplacer par ma version"),
          danger: true,
        });
        if (!replace) return;
        await write();
      }
      if (held.current.doc === doc) setSaved(mine);
      setNote(tr("Enregistré."));
      setErr("");
    } catch (e) {
      setErr(errorText(e));
    } finally {
      saving.current = false;
    }
  };
  const info = TABS.find((t) => t.id === tab);

  return (
    <section
      className="page wide mem"
      onKeyDown={(e) => {
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
          e.preventDefault();
          void save();
        }
      }}
    >
      <header className="page-head">
        <div>
          <h1>{tr("Mémoire")} <Info about={tr("Mémoire")}>{info?.help}{" "}{provider ? tr("Fournisseur de mémoire : {0}. ", provider) : ""}{tr("Une modification vaut pour les")}{" "}<b>{tr("nouvelles")}</b>{" "}{tr("sessions (le bloc est figé à la création d'une session).")}</Info></h1>
        </div>
        {tab === "soul" && (
          <select className="input narrow" aria-label={tr("Agent")} value={profile} onChange={(e) => {
              const p = e.target.value;
              void leave(() => setProfile(p));
            }}>
            {(profiles.length ? profiles : [{ name: "default" } as ProfileInfo]).map((p) => (
              <option key={p.name} value={p.name}>
                {agentName(p.name, p.display_name)}
              </option>
            ))}
          </select>
        )}
      </header>
      <div className="tabs" role="tablist">
        {TABS.map((t) => (
          <button key={t.id} role="tab" aria-selected={tab === t.id} className={`tab${tab === t.id ? " on" : ""}`} onClick={() => tab !== t.id && void leave(() => setTab(t.id))}>
            {t.label}
          </button>
        ))}
      </div>
      <Err text={err} />
      {note && <div className="banner stuck" role="status">{note}</div>}
      {dialogs}
      {proposal && (
        <div className="card consolidation" role="region" aria-label={tr("Consolidation proposée")}>
          <div className="card-title">{tr("Consolidation proposée")}</div>
          {proposal.summary && <div className="muted small">{proposal.summary}</div>}
          <ul className="cons-list">
            {entryDiff(proposal.before, proposal.after).map((d, i) => (
              <li key={i} className={`cons-${d.kind}`}>
                <span className="cons-mark" aria-hidden="true">{d.kind === "added" ? "+" : d.kind === "removed" ? "−" : " "}</span>
                <span data-content>{inlineCode(d.text)}</span>
              </li>
            ))}
          </ul>
          {proposal.stale ? (
            <div className="banner error">{tr("La mémoire a changé depuis : écartez cette proposition.")}</div>
          ) : null}
          <div className="card-actions">
            <button className="btn primary" disabled={busy || proposal.stale || dirty} title={dirty ? tr("Enregistrez ou annulez vos modifications d'abord") : undefined} onClick={() => decide(proposal, "approve")}>
              {tr("Appliquer")}
            </button>
            <button className="btn" disabled={busy} onClick={() => decide(proposal, "reject")}>
              {tr("Écarter")}
            </button>
            <span className="muted small">{tr("L'ancien texte est sauvegardé avant l'écriture.")}</span>
          </div>
        </div>
      )}
      <DocPanel
        key={`${tab}:${profile}`}
        label={info?.label ?? tr("Document")}
        title={tab === "soul" ? tr("soul.md · {0}", profile) : tab}
        markdown
        value={text}
        viewValue={tab === "soul" ? undefined : entriesOf(text).join("\n\n---\n\n")}
        onChange={setText}
        dirty={dirty}
        empty={tr("Rien d'enregistré pour l'instant. Utilisez Modifier pour écrire.")}
        rows={18}
      />
      <div className={`card-actions save-bar${dirty ? "" : " idle"}`}>
        <button
          className="btn primary"
          disabled={!dirty}
          title={tr("Enregistrer (Ctrl+S)")}
          onClick={() => void save()}
        >
          {tr("Enregistrer")}
        </button>
        <button className="btn" disabled={!dirty} onClick={() => setText(saved)}>
          {tr("Annuler les changements")}
        </button>
        {tab !== "soul" && cons.enabled && (
          <button className="btn" disabled={busy} title={tr("Un modèle relit la mémoire et propose une version plus courte ; rien n'est écrit sans votre accord")} onClick={reviewNow}>
            {tr("Proposer une consolidation")}
          </button>
        )}
        {tab !== "soul" && <span className="muted small">{trn(entriesOf(text).length, "{0} entrée", "{0} entrées")} · {trn(text.length, "{0} caractère", "{0} caractères")}</span>}
      </div>
    </section>
  );
}
