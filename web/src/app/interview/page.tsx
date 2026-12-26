import { tr } from "@/lib/i18n";
import { InterviewPage } from "@/components/InterviewPage";

export const metadata = { title: tr("Neo — Questions"), referrer: "no-referrer" as const, robots: { index: false } };

export default function Page() {
  return <InterviewPage />;
}
