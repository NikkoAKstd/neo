import { tr } from "@/lib/i18n";
import { MemoryPage } from "@/components/MemoryPage";

export const metadata = { title: tr("Neo — Mémoire") };

export default function Page() {
  return <MemoryPage />;
}
