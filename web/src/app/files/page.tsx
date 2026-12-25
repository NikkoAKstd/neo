import { tr } from "@/lib/i18n";
import { Files } from "@/components/Files";

export const metadata = { title: tr("Neo — Fichiers") };

export default function Page() {
  return <Files />;
}
