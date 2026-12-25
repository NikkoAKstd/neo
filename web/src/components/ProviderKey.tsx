"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useState } from "react";
import Link from "next/link";
import { listProviders, setEnv, testProvider, type ProviderOpt, type ProviderRow } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Icon } from "./Icon";

/** Le secret qui manque à un fournisseur, quand une simple clé suffit (OAuth et harnais externes se règlent ailleurs). */
export const missingKeyOf = (p: ProviderRow): string => (!p.credentials_set && p.auth === "api_key" ? p.api_key_env : "");

/** Pourquoi la clé n'a pas été gardée. Sans coffre configuré, cette page ne peut pas en ranger une : on dit où la mettre. */
export const keyErrorText = (e: unknown, envVar: string): string => {
  const text = errorText(e);
  return /secret vault is unavailable: no key configured/.test(text)
    ? tr("Ce serveur ne peut pas garder de clé depuis cette page : son coffre n'est pas configuré. Ajoutez la ligne {0}=votre-clé au fichier .env de son dossier (ou lancez « neo setup » sur le serveur), puis rechargez cette page.", envVar)
    : text;
};

/** Une clé d'API à coller pour un fournisseur déjà déclaré : rangée dans le coffre du serveur, puis essayée tout de suite. */
export function ProviderKeyForm({ provider, envVar, onSaved }: { provider: string; envVar: string; onSaved: (detail: string) => void }) {
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  return (
    <form
      className="key-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (!key.trim() || busy) return;
        setBusy(true);
        setErr("");
        void (async () => {
          try {
            await setEnv(envVar, key.trim());
            setKey("");
            const r = await testProvider(provider);
            // Gardée même si l'essai échoue (réseau coupé…) : le message dit ce qu'il en est.
            if (r.ok) onSaved(r.detail);
            else setErr(tr("Clé enregistrée, mais l'essai a échoué : {0}", r.detail));
          } catch (x) {
            setErr(keyErrorText(x, envVar));
          } finally {
            setBusy(false);
          }
        })();
      }}
    >
      <input
        className="input mono"
        type="password"
        autoComplete="off"
        value={key}
        placeholder={envVar}
        aria-label={tr("Clé d'API de {0}", provider)}
        onChange={(e) => setKey(e.target.value)}
      />
      <button type="submit" className="btn primary" disabled={busy || !key.trim()}>
        {busy ? tr("Essai…") : tr("Enregistrer la clé")}
      </button>
      {err && (
        <p className="inline-error" role="alert">
          {err}
        </p>
      )}
    </form>
  );
}

/** Le fournisseur qui sert ce modèle, quand il n'a pas de quoi se connecter. */
export function lockedProvider(model: string, providers: ProviderOpt[]): ProviderOpt | null {
  const p = providers.find((x) => x.models.includes(model) || x.model_details?.some((d) => d.id === model || d.alias === model));
  return p && p.authenticated === false ? p : null;
}

/**
 * Écran vide, première visite : le modèle n'a pas de clé, donc aucun message n'aurait de réponse. On le dit avant, avec
 * de quoi régler ça sur place ; sans le droit de le faire, on dit à qui s'adresser.
 */
export function MissingKeyNotice({ provider, onReady }: { provider: ProviderOpt; onReady: () => void }) {
  const [row, setRow] = useState<ProviderRow | null>(null);
  const [asked, setAsked] = useState(false);
  useEffect(() => {
    let live = true;
    listProviders()
      .then((r) => live && setRow(r.providers.find((x) => x.name === provider.slug) ?? null))
      .catch(() => undefined)
      .finally(() => live && setAsked(true));
    return () => {
      live = false;
    };
  }, [provider.slug]);
  if (!asked) return null;
  const envVar = row ? missingKeyOf(row) : "";
  return (
    <section className="key-notice" aria-label={tr("Clé manquante")}>
      <p>
        <Icon name="shield" size={16} />{" "}
        <b>{tr("Clé d'API manquante pour « {0} ».", provider.name)}</b>{" "}
        {row ? tr("Sans elle, vos messages resteront sans réponse.") : tr("Un administrateur doit l'ajouter.")}
      </p>
      {envVar && <ProviderKeyForm provider={provider.slug} envVar={envVar} onSaved={onReady} />}
      {row && (
        <p className="muted small">
          <Link href="/settings/?tab=models">{tr("Utiliser un autre fournisseur ou un modèle local")}</Link>
        </p>
      )}
    </section>
  );
}
