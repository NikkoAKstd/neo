"use client";

import { profiles } from "@/lib/settings";
import { ApiKeys } from "./ApiKeys";
import { ChatAccounts } from "./ChatAccounts";
import { Connections } from "./Connections";
import { ModelKeys } from "./ModelKeys";
import { Err, useLoad } from "./common";

/** D'où l'on parle à ses agents en dehors de neo : Slack et Teams, et les programmes qui ont une clé. */
export function IntegrationsTab() {
  const agents = useLoad(profiles);
  return (
    <div className="stack-lg">
      <Err text={agents.err} />
      <Connections />
      <ModelKeys />
      <ChatAccounts />
      <ApiKeys agents={agents.data ?? []} />
    </div>
  );
}
