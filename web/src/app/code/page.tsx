import { tr } from "@/lib/i18n";
import { Chat } from "@/components/Chat";

export const metadata = { title: tr("Neo — Code") };

export default function Page() {
  return <Chat surface="code" />;
}
