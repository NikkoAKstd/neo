// Settings of a feature that is off are left out of the forms (#154): only its switch stays. Add a row only after
// checking that the server does not read those settings while the switch is off.
const GATES: [prefix: string, switches: string[]][] = [
  ["chat.slack.", ["chat.slack.enabled"]],
  ["chat.teams.", ["chat.teams.enabled"]],
  ["chat.", ["chat.slack.enabled", "chat.teams.enabled"]],
  ["code.", ["code.enabled"]],
  ["web.extract.", ["web.extract.enabled"]],
  ["web.browser.", ["web.browser.enabled"]],
  ["computer.desktop.", ["computer.desktop.enabled"]],
  ["delegation.fan_out.", ["delegation.fan_out.enabled"]],
  ["delegation.workflow.", ["delegation.workflow.enabled"]],
  ["enterprise.scim.", ["enterprise.scim.enabled"]],
  ["metrics.", ["metrics.enabled"]],
  ["tools.process.", ["tools.process.enabled"]],
  ["tools.checkpoints.", ["tools.checkpoints.enabled"]],
  ["tools.code_intel.", ["tools.code_intel.enabled"]],
];

export const SWITCHES: string[] = [...new Set(GATES.flatMap(([, s]) => s))];

/** Whether the setting belongs to a feature that is off. `value` reads a switch as written in the file; a switch the
 *  server does not report hides nothing. The first matching row decides. */
export function isOff(key: string, value: (sw: string) => unknown): boolean {
  if (SWITCHES.includes(key)) return false;
  const row = GATES.find(([prefix]) => key.startsWith(prefix));
  return !!row && row[1].every((sw) => value(sw) === false);
}
