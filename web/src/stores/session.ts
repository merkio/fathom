// Getting in: the token, the link to the server, and what keeps running while the page is open.
import { defineStore } from "pinia";
import { ref } from "vue";
import { Link, type LinkState } from "@/protocol/link";
import { forgetToken, keepToken, socketUrl, takeToken } from "@/protocol/token";
import { handle, onLinkState } from "./events";
import { setTransport } from "./server";
import { useWorkspace } from "./workspace";

export type Phase = "token" | "app" | "outdated";

export const useSession = defineStore("session", () => {
  const phase = ref<Phase>("app");
  const message = ref("");
  let link: Link | null = null;

  function onState(state: LinkState): void {
    onLinkState(state);
    if (state.kind !== "refused") return;
    message.value = state.reason;
    if (state.refusal === "version") phase.value = "outdated";
    else {
      forgetToken();
      phase.value = "token";
    }
  }

  function connect(token: string): void {
    link?.close();
    phase.value = "app";
    link = new Link({ url: socketUrl(window.location), token, onState, onEvent: handle });
    setTransport(link);
    link.start();
  }

  function enter(token: string): void {
    keepToken(token);
    message.value = "";
    connect(token);
  }

  function start(): void {
    const token = takeToken();
    if (token) connect(token);
    else phase.value = "token";

    // The printed address pasted into an open page changes only the fragment.
    window.addEventListener("hashchange", () => {
      if (!window.location.hash.includes("token=")) return;
      const given = takeToken();
      if (given) connect(given);
    });

    const workspace = useWorkspace();
    // Changed tabs are written at most every two seconds, and when the page goes away.
    setInterval(() => workspace.saveChangedTabs(Date.now()), 250);
    window.addEventListener("pagehide", () => workspace.flushAllTabs());
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") workspace.flushAllTabs();
      else link?.retryNow();
    });
    window.addEventListener("online", () => link?.retryNow());
  }

  return { phase, message, start, enter };
});
