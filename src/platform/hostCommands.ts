import { useRemote } from "./remote";

/** The connection that owns project commands. Local builds have all their own commands. */
export function commandSession() {
  return useRemote.getState().session;
}

export function hostSupports(command: string) {
  const session = commandSession();
  return !session || session.commands.includes(command);
}
