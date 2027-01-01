"use client";

import { useEffect, useState } from "react";
import type { ConnectorFile } from "@/lib/connectorFiles";
import { downloadFile, fetchObjectUrl } from "@/lib/files";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { useConvState } from "@/lib/useConversation";

/** One file: an image is shown, anything else downloads. */
function One({ path, file }: { path: string; file: ConnectorFile }) {
  const [url, setUrl] = useState("");
  const [err, setErr] = useState("");
  useEffect(() => {
    if (!file.image) return;
    let live = true;
    let made = "";
    fetchObjectUrl(path).then(
      (u) => {
        made = u;
        if (live) setUrl(u);
        else URL.revokeObjectURL(u);
      },
      () => undefined,
    );
    return () => {
      live = false;
      if (made) URL.revokeObjectURL(made);
    };
  }, [path, file.image]);
  return (
    <figure className="connector-file" data-content>
      {url && <img src={url} alt={file.name} />}
      <figcaption>
        <button type="button" className="btn ghost" onClick={() => void downloadFile(path, file.name).catch((e) => setErr(errorText(e)))}>
          {tr("Télécharger {0}", file.name)}
        </button>
        {err && <span className="muted small"> {err}</span>}
      </figcaption>
    </figure>
  );
}

/** The files a connector sent back, under the tool that got them. */
export function ConnectorFiles({ files }: { files: ConnectorFile[] }) {
  const { storedId } = useConvState();
  if (!files.length || !storedId) return null;
  return (
    <div className="connector-files">
      {files.map((f) => (
        <One key={f.path} path={`/workspace/${storedId}/${f.path}`} file={f} />
      ))}
    </div>
  );
}
