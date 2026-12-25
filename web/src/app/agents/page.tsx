import { tr } from "@/lib/i18n";
import { AgentBuilder } from "@/components/AgentBuilder";

export const metadata = { title: tr("Neo — Éditeur d'agent") };

export default function Page() {
  return <AgentBuilder />;
}
