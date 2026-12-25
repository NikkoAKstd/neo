"use client";

import { tr } from "@/lib/i18n";
import { FilePick } from "../FilePick";
import { useRef, useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { createStarters, importApply, importPreview, listStarters, type ImportPlan } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";

const LABEL: Record<string, string> = { new: tr("à importer"), exists: tr("déjà là (gardé)"), secret: tr("secret (retenu)"), invalid: tr("ignoré") };
const KIND: Record<string, string> = { soul: tr("âme"), memory: tr("mémoire"), user: tr("profil"), skill: "skill" };

/** Reprendre un autre agent (zip de son dossier) en aperçu d'abord, sans rien écraser ; projets de départ. */
export function ImportPanel() {
  const [file, setFile] = useState<File | null>(null);
  const [plan, setPlan] = useState<ImportPlan | null>(null);
  const [err, setErr] = useState("");
  const [msg, setMsg] = useState("");
  const [busy, setBusy] = useState(false);
  const starters = useLoad(listStarters);

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setErr("");
    setMsg("");
    try {
      await f();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const pick = (f: File | null) => {
    setFile(f);
    setPlan(null);
    if (f) void run(async () => setPlan(await importPreview(f)));
  };
  const apply = () =>
    file &&
    run(async () => {
      const r = await importApply(file);
      setPlan(r);
      setMsg(tr("{0} élément(s) importé(s).", r.written ?? 0));
    });
  const missing = (starters.data?.starters ?? []).filter((s) => !s.created);
  return (
    <section className="panel form">
      <div className="card-title">{tr("Reprendre un autre agent")} <Info about={tr("Reprendre un autre agent")}>{tr("Zip du dossier d'un autre agent (")}<code>SOUL.md</code>, <code>memories/</code>, <code>skills/</code>{tr("). Aperçu d'abord ; rien n'est écrasé et les fichiers qui ressemblent à un secret sont retenus.")}</Info></div>
      <Err text={err} />
      <FilePick label={tr("Choisir un zip")} accept=".zip,application/zip" file={file} onPick={pick} />
      {plan && (
        <>
          <ul className="folders">
            {plan.items.map((i) => (
              <li key={i.path} className="small">
                <b>{KIND[i.kind] ?? i.kind}</b> <code>{i.target}</code> <span className={i.status === "new" ? "t-ok" : "muted"}>{LABEL[i.status]}</span>
              </li>
            ))}
            {plan.items.length === 0 && <li className="muted small">{tr("Rien de reconnu dans ce zip.")}</li>}
          </ul>
          <div className="row-actions">
            <button type="button" className="btn primary" disabled={busy || !plan.counts.new || plan.written !== undefined} onClick={() => void apply()}>
              <Icon name="download" size={15} />{" "}{tr("Importer {0} élément(s)", plan.counts.new ?? 0)}
            </button>
          </div>
        </>
      )}
      {msg && <div className="banner ok">{msg}</div>}
      <div className="card-title">{tr("Projets de départ")} <Info about={tr("Projets de départ")}>{tr("« Système » donne à l'agent le dossier de l'appli (config, skills, agents) pour l'entretenir.")}</Info></div>
      {missing.length === 0 ? (
        <p className="muted small">{tr("Tous les projets de départ existent déjà.")}</p>
      ) : (
        <div className="row-actions">
          <button
            type="button"
            className="btn"
            disabled={busy}
            onClick={() =>
              void run(async () => {
                await createStarters(missing.map((s) => s.id));
                setMsg(tr("Créés : {0}.", missing.map((s) => s.name).join(", ")));
                starters.reload();
              })
            }
          >
            {tr("Créer")}{" "}{missing.map((s) => s.name).join(", ")}
          </button>
        </div>
      )}
    </section>
  );
}
