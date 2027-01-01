// What a person still has to set up for themselves (#174): the services to connect, the Slack or Teams account to
// link. Nothing when there is nothing to do. Tested in setupLeft.test.ts.
import { tr } from "./i18n";
import type { ChatAccounts, Connection } from "./settings";

export function setupLeft(connections: Connection[], chat: ChatAccounts | null): string[] {
  const out = connections.filter((c) => !c.connected).map((c) => tr("Connecter votre compte {0}", c.name));
  if (chat?.platforms.some((p) => p.open && p.connected) && !chat.accounts.length) out.push(tr("Lier votre compte Slack ou Teams"));
  return out;
}
