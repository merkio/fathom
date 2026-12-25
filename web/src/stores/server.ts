// The server: what it told us at the handshake, sending commands, and the status line.
import type { Command, DialectInfo, DriverKind, Welcome } from "@protocol";
import { defineStore } from "pinia";
import { computed, ref, shallowRef } from "vue";
import type { LinkState } from "@/protocol/link";
import { ANSI } from "@/sql/engine";

export interface Transport {
  /** `false`: there is no connection, and the command is gone. */
  send(command: Command): boolean;
}

export const SECRETS_IN_MEMORY =
  "Passwords and keys are kept in memory only: they must be typed again after a restart.";

export type Status = { kind: "info" | "error"; text: string };

let transport: Transport = { send: () => false };

export function setTransport(to: Transport): void {
  transport = to;
}

export const useServer = defineStore("server", () => {
  const welcome = shallowRef<Welcome | null>(null);
  const link = shallowRef<LinkState>({ kind: "connecting" });
  const status = ref<Status | null>(null);
  /** Changes whenever cached completions may be out of date. */
  const generation = ref(0);

  const online = computed(() => link.value.kind === "ready");
  const driverKinds = computed<DriverKind[]>(() => welcome.value?.dialects.map((d) => d.kind) ?? []);
  const secretsNote = computed(() =>
    welcome.value && !welcome.value.host.secrets_persist ? SECRETS_IN_MEMORY : null,
  );

  function send(command: Command): boolean {
    const sent = transport.send(command);
    // Said, so that nothing the user asked for disappears silently.
    if (!sent) status.value = { kind: "info", text: "Not connected to the server; nothing was sent." };
    return sent;
  }

  function dialect(kind: DriverKind): DialectInfo {
    return welcome.value?.dialects.find((d) => d.kind === kind) ?? ANSI;
  }

  function info(text: string): void {
    status.value = { kind: "info", text };
  }

  function error(text: string): void {
    status.value = { kind: "error", text };
  }

  return { welcome, link, status, generation, online, driverKinds, secretsNote, send, dialect, info, error };
});
