import { tr } from "@/lib/i18n";
import { WorkspacesRedirect } from "@/components/WorkspacesRedirect";

export const metadata = { title: tr("Neo — Projets") };

/** Ancienne adresse : les espaces partagés vivent dans la page Projets. */
export default function Page() {
  return <WorkspacesRedirect />;
}
