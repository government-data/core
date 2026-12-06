/**
 * Adding a machine from Settings → Machines (decisions 0029 and 0066 step
 * 11): which roles can be asked for, and what the API's answer lets the page
 * show. The token in it is a secret: whoever calls this keeps the outcome in
 * the component's state alone and drops it when the panel closes.
 */

import type { JoinToken, MachinesApi } from "./machinesApi";

/**
 * A role Settings → Machines asks a join token for: one the installed
 * modules' `topology` declares, as `GET /machines/join-roles` lists them
 * (quality-sdk decision 0013, ruling R3 of 2026-11-29). The machine's files
 * come from the module once it is approved.
 */
export type JoinRole = string;

/**
 * Whether the page offers to add a machine: to whoever may do
 * `admin:ManageMachines`, while the installation has a CA (without one the
 * API issues no token, and the page says so).
 */
export function canAddMachine(manages: boolean, canJoin: boolean): boolean {
  return manages && canJoin;
}

/** What the page shows once, from the API's answer. */
export type JoinOutcome =
  /** The command to run on the new server as root; it holds the token. */
  | { kind: "command"; command: string; role: string; expiresAt: number }
  /**
   * The token alone: the API built no command, as nothing installs this
   * role yet or the installation's public address is not HTTPS (the answer
   * does not say which).
   */
  | { kind: "token"; token: string; role: string; expiresAt: number };

/** What the answer lets the page show: the command when there is one. */
export function joinOutcome(answer: JoinToken): JoinOutcome {
  const common = { role: answer.role, expiresAt: answer.expires_at };
  return answer.install
    ? { kind: "command", command: answer.install.command, ...common }
    : { kind: "token", token: answer.token, ...common };
}

/** Ask for a join token of `role` and say what to show. */
export async function requestJoin(api: MachinesApi, role: JoinRole): Promise<JoinOutcome> {
  return joinOutcome(await api.issueJoinToken(role));
}
