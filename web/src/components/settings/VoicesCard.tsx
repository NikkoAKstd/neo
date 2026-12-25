"use client";

import { tr } from "@/lib/i18n";
import { FilePick } from "../FilePick";
import { Menu } from "../Menu";
import { useEffect, useRef, useState } from "react";
import { Err, useLoad } from "./common";
import { useDialogs } from "../Dialogs";
import { errorText } from "@/lib/rpc";
import { canRecord, startRecording, type Recording } from "@/lib/voice";
import { addVoice, deleteVoice, listVoices, testVoice, toWavDataUrl, MAX_SECONDS } from "@/lib/voices";
import { Info } from "../Info";

/** Les voix clonées de l'utilisateur : en ajouter une (micro ou fichier), l'essayer, l'effacer. */
export function VoicesCard() {
  const list = useLoad(listVoices);
  const [name, setName] = useState("");
  const [model, setModel] = useState("");
  const [sound, setSound] = useState<Blob | null>(null);
  const [rec, setRec] = useState<Recording | null>(null);
  const [consent, setConsent] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [played, setPlayed] = useState("");
  const { confirm, dialogs } = useDialogs();
  // Connu du navigateur seulement : après le premier rendu, pour rester conforme à la page statique.
  const [mic, setMic] = useState(false);
  useEffect(() => setMic(canRecord()), []);
  const live = useRef<Recording | null>(null);
  live.current = rec;
  // Le micro est relâché si l'on quitte l'écran en cours d'enregistrement.
  useEffect(() => () => live.current?.cancel(), []);

  const data = list.data;
  const chosen = model || data?.models[0] || "";
  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setErr("");
    try {
      await f();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const record = () =>
    run(async () => {
      if (rec) {
        setSound(await rec.stop());
        setRec(null);
      } else {
        setSound(null);
        setRec(await startRecording());
      }
    });
  const save = () =>
    run(async () => {
      if (!sound) return;
      await addVoice(name.trim(), chosen, await toWavDataUrl(sound));
      setName("");
      setSound(null);
      setConsent(false);
      list.reload();
    });

  return (
    <section className="panel form" aria-label={tr("Voix")}>
      <div className="card-title">{tr("Voix")} <Info about={tr("Voix")}>{tr("Enregistrez votre voix, puis demandez à l'agent un fichier audio « avec ma voix ». L'extrait reste sur ce serveur et part chez OpenRouter à chaque génération (payante).")}</Info></div>
      {data && !data.available && <p className="error small">{tr("Il faut un provider OpenRouter avec sa clé.")}</p>}
      {!!data?.voices.length && (
        <ul className="rows">
          {data.voices.map((v) => (
            <li key={v.id}>
              <div className="row-main static">
                <span>{v.name}</span>
                <span className="muted small">{v.model}</span>
              </div>
              <div className="row-ctl">
                <button type="button" className="btn" disabled={busy || !data.available} onClick={() => void run(async () => setPlayed((await testVoice(v.id)).data_url))}>{tr("Tester")}</button>
                <Menu
                  label={tr("Actions de la voix {0}", v.name)}
                  disabled={busy}
                  items={[{ label: tr("Supprimer"), icon: "trash", danger: true, onSelect: () => void confirm({ title: tr("Supprimer la voix « {0} » ?", v.name), ok: tr("Supprimer"), danger: true }).then((yes) => { if (yes) void run(async () => { await deleteVoice(v.id); list.reload(); }); }) }]}
                />
              </div>
            </li>
          ))}
        </ul>
      )}
      {played && <audio controls autoPlay src={played} aria-label={tr("Essai de la voix")} />}
      <label className="field">{tr("Nom de la voix")}<input className="input" value={name} maxLength={40} onChange={(e) => setName(e.target.value)} placeholder={tr("ma voix")} /></label>
      <label className="field">
        {tr("Modèle de clonage")}
        <select className="input" value={chosen} onChange={(e) => setModel(e.target.value)}>
          {(data?.models ?? []).map((m) => (
            <option key={m} value={m}>{m}</option>
          ))}
        </select>
      </label>
      <details className="small">
        <summary>{tr("Texte à lire (une minute)")}</summary>
        <p>{tr("« Bonjour, je prête ma voix à mon assistant. Aujourd'hui, le ciel est clair et la ville s'éveille doucement. Je vais parler naturellement, avec des questions, des pauses et un peu d'enthousiasme : est-ce que tout s'entend bien ? Parfait, continuons encore quelques instants. »")}</p>
      </details>
      <div className="card-actions">
        {mic && <button type="button" className="btn" disabled={busy} onClick={() => void record()}>{rec ? tr("Arrêter l'enregistrement") : tr("Enregistrer au micro")}</button>}
        <FilePick label={tr("Choisir un fichier audio")} accept="audio/*" disabled={!!rec} file={sound instanceof File ? sound : null} onPick={setSound} />
      </div>
      {rec && <p className="small" role="status">{tr("Enregistrement en cours ({0} secondes au plus sont gardées).", MAX_SECONDS)}</p>}
      {sound && <p className="small muted" role="status">{tr("Extrait prêt.")}</p>}
      <label className="check"><input type="checkbox" checked={consent} onChange={(e) => setConsent(e.target.checked)} /> {tr("C'est ma voix ; j'accepte de l'envoyer à OpenRouter (payant).")}</label>
      <div className="card-actions">
        <button type="button" className="btn primary" disabled={busy || !!rec || !sound || !consent || !name.trim()} onClick={() => void save()}>{tr("Ajouter la voix")}</button>
      </div>
      <Err text={err || list.err} />
      {dialogs}
    </section>
  );
}
