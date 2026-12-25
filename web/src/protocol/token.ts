// The access token: taken from `#token=`, removed from the address bar, kept for this tab only.

const KEY = "fathom.token";

export interface TokenEnvironment {
  location: { hash: string; pathname: string; search: string };
  history: { replaceState(data: unknown, unused: string, url: string): void };
  storage: Pick<Storage, "getItem" | "setItem" | "removeItem">;
}

export function browserEnvironment(): TokenEnvironment {
  return { location: window.location, history: window.history, storage: window.sessionStorage };
}

export function takeToken(env: TokenEnvironment = browserEnvironment()): string | null {
  const fragment = new URLSearchParams(env.location.hash.replace(/^#/, ""));
  const given = fragment.get("token");
  if (fragment.has("token")) {
    fragment.delete("token");
    const rest = fragment.toString();
    env.history.replaceState(
      null,
      "",
      env.location.pathname + env.location.search + (rest ? `#${rest}` : ""),
    );
  }
  if (given) {
    env.storage.setItem(KEY, given);
    return given;
  }
  return env.storage.getItem(KEY);
}

export function keepToken(token: string, env: TokenEnvironment = browserEnvironment()): void {
  env.storage.setItem(KEY, token);
}

export function forgetToken(env: TokenEnvironment = browserEnvironment()): void {
  env.storage.removeItem(KEY);
}

export function socketUrl(location: { protocol: string; host: string }): string {
  return `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws`;
}
