import { tr } from "@/lib/i18n";
import { Projects } from "@/components/Projects";

export const metadata = { title: tr("Neo — Projets") };

export default function Page() {
  return <Projects />;
}
