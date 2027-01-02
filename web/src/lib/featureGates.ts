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
  ["mcp.", ["mcp.enabled"]],
  ["skills.hub.", ["skills.hub.enabled"]],
  ["skills.", ["skills.enabled"]],
  ["api.", ["api.enabled"]],
  ["rooms.", ["rooms.enabled"]],
  ["semantic.", ["semantic.enabled"]],
  ["memory.consolidation.", ["memory.consolidation.enabled"]],
  ["tools.process.", ["tools.process.enabled"]],
  ["tools.checkpoints.", ["tools.checkpoints.enabled"]],
  ["tools.code_intel.", ["tools.code_intel.enabled"]],
];

// Read whatever the switch says (`rooms.max_members` also bounds shared workspaces).
const ALWAYS = ["rooms.max_members"];

// Settings of one value of a choice: left out while another value is chosen.
const CHOICES: [prefix: string, choice: string, wanted: string][] = [["memory.http.", "memory.provider", "http"]];

export const CHOSEN_BY: string[] = CHOICES.map(([, choice]) => choice);

export const SWITCHES: string[] = [...new Set(GATES.flatMap(([, s]) => s))];

/** Whether the setting belongs to a feature that is off. `value` reads a switch as written in the file; a switch the
 *  server does not report hides nothing. A nested feature is off when it, or the one around it, is. */
export function isOff(key: string, value: (sw: string) => unknown): boolean {
  if (SWITCHES.includes(key) || ALWAYS.includes(key)) return false;
  const chosen = CHOICES.find(([prefix]) => key.startsWith(prefix));
  if (chosen && typeof value(chosen[1]) === "string" && value(chosen[1]) !== chosen[2]) return true;
  return GATES.some(([prefix, switches]) => key.startsWith(prefix) && switches.every((sw) => value(sw) === false));
}
