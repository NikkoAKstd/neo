import { tr } from "@/lib/i18n";
import { Rooms } from "@/components/Rooms";

export const metadata = { title: tr("Neo — Salons") };

export default function Page() {
  return <Rooms />;
}
