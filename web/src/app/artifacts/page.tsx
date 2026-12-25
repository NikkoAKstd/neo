import { tr } from "@/lib/i18n";
import { ArtifactsPage } from "@/components/Artifacts";

export const metadata = { title: tr("Neo — Artefacts") };

export default function Page() {
  return <ArtifactsPage />;
}
