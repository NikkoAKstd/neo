import { tr } from "@/lib/i18n";
import { Oracle } from "@/components/Oracle";

export const metadata = { title: tr("Neo — Oracle") };

export default function Page() {
  return <Oracle />;
}
