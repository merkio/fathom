// Ported from `presenter/tests/assistant.rs`, `inline.rs` and `palette.rs`, with the browser's
// key bindings.
import type { AiAsk, AssistReply, InlineSettings, KeyCombo } from "@protocol";
import { describe, expect, it } from "vitest";
import { overallKind, useAi } from "@/stores/ai";
import { DEBOUNCE_MS, eligible, useInline } from "@/stores/inline";
import { ACTIONS, DEFAULTS, formatCombo, keyName, matchesCombo, reserved, useKeys } from "@/stores/keys";
import { usePalette } from "@/stores/palette";
import { connected, customersResult, keyedSchema, named, names, profile, setup, type Harness } from "./harness";

function providers(h: Harness) {
  const ai = useAi();
  ai.setProviders([
    ["ollama", false],
    ["openai", true],
  ]);
  h.handle({ AiSettings: { Ok: { provider: "ollama", model: "m" } } });
  h.take();
  return ai;
}

/** Connected with a schema, a provider and a model. */
function ready(of = profile()) {
  const c = connected(setup(), of);
  c.h.handle({ Schema: { session: 1, result: { Ok: keyedSchema() } } });
  return { ...c, ai: providers(c.h) };
}

const asked = (h: Harness): AiAsk => named(h.take(), "AiAsk")[0]!;
const reply = (partial: Partial<AssistReply> = {}): AssistReply => ({
  text: "SELECT 1",
  sql: "SELECT 1",
  explanation: "",
  safety: { statements: ["Read"], parse_error: null },
  warning: null,
  usage: null,
  ...partial,
});

describe("AI assistant", () => {
  it("needs a provider, a model and a key", () => {
    const { h } = connected();
    const ai = useAi();
    ai.setProviders([["openai", true]]);
    ai.input = "x";
    ai.ask("Generate");
    expect(h.server.status?.text).toContain("provider");
    ai.settings = { provider: "openai", model: "m" };
    ai.ask("Generate");
    expect(h.server.status?.text).toContain("API key");
    expect(h.take()).toEqual([]);
  });

  it("sends the schema and the question, and no rows by default", () => {
    const { h, ai, tab } = ready();
    h.w.setText(tab, "  ");
    ai.input = " revenue ";
    ai.ask("Generate");
    const sent = asked(h);
    expect(sent.task).toEqual({ Generate: { question: "revenue", current_sql: null } });
    expect(sent.schema).toEqual(keyedSchema());
    expect(sent.sample_rows).toBeNull();
    expect(ai.input).toBe("");
    expect(ai.streaming).toBe(true);
  });

  it("shares rows only when ticked, at most five and for one request", () => {
    const { h, ai, tab } = ready();
    h.w.setText(tab, "select * from customers");
    h.w.run(tab);
    const rows = customersResult();
    rows.rows = [...rows.rows, ...rows.rows, ...rows.rows];
    h.handle({ QueryFinished: { tab, result: { Ok: rows } } });
    h.take();
    ai.includeRows = true;
    ai.ask("Explain");
    expect(asked(h).sample_rows?.rows).toHaveLength(5);
    expect(ai.includeRows).toBe(false);
    ai.onFinished(ai.run!.id, { Ok: reply() });
    ai.ask("Explain");
    expect(asked(h).sample_rows).toBeNull();
    // Ticked with nothing to share.
    ai.onFinished(ai.run!.id, { Ok: reply() });
    h.w.tab(tab)!.state = { kind: "idle" };
    ai.includeRows = true;
    ai.ask("Explain");
    expect(asked(h).sample_rows).toBeNull();
  });

  it("needs SQL to explain or optimise, and a failure to fix", () => {
    const { h, ai, tab } = ready();
    ai.ask("Optimize");
    expect(h.server.status?.text).toContain("SQL in the editor");
    ai.ask("Fix");
    expect(h.server.status?.text).toContain("did not fail");
    h.w.setText(tab, "selec 1");
    h.w.run(tab);
    h.handle({ QueryFinished: { tab, result: { Err: "syntax" } } });
    h.w.setText(tab, "edited since");
    h.take();
    ai.fixLastError();
    expect(asked(h).task).toEqual({ Fix: { sql: "selec 1", error: "syntax" } });
    expect(h.layout.sideTab).toBe("ai");
    expect(h.layout.prefs.side_panel).toBe(true);
  });

  it("streams, ignores stale events, stops only while streaming and keeps text on failure", () => {
    const { h, ai } = ready();
    ai.stop();
    expect(h.take()).toEqual([]);
    ai.input = "q";
    ai.ask("Generate");
    const id = ai.run!.id;
    h.take();
    h.handle({ AiText: { id: id + 1, text: "stale" } });
    h.handle({ AiText: { id, text: "SEL" } });
    h.handle({ AiText: { id, text: "ECT" } });
    expect(ai.run!.text).toBe("SELECT");
    ai.input = "again";
    ai.ask("Generate");
    ai.stop();
    expect(h.take()).toEqual([{ AiStop: id }]);
    h.handle({ AiFinished: { id, result: { Err: "quota" } } });
    expect(ai.run).toMatchObject({ text: "SELECT", state: { kind: "failed", error: "quota" } });
    expect(h.server.status?.text).toContain("quota");
    ai.stop();
    expect(h.take()).toEqual([]);
  });

  it("puts SQL into the editor and never runs it", () => {
    const { h, ai, tab } = ready();
    h.w.setText(tab, "select 0;\n");
    ai.input = "q";
    ai.ask("Generate");
    ai.insertSql(false);
    expect(h.w.tab(tab)!.text).toBe("select 0;\n");
    h.handle({ AiFinished: { id: ai.run!.id, result: { Ok: reply({ sql: "DROP TABLE x" }) } } });
    h.take();
    ai.insertSql(false);
    expect(h.w.tab(tab)!.text).toBe("select 0;\n\nDROP TABLE x");
    ai.insertSql(true);
    expect(h.w.tab(tab)!.text).toBe("DROP TABLE x");
    expect(h.take()).toEqual([]);
    ai.dismiss();
    expect(ai.run).toBeNull();
  });

  it("keeps chat history for chat only, and can clear it", () => {
    const { h, ai } = ready();
    const say = (mode: "Chat" | "Generate", text: string) => {
      ai.input = text;
      ai.ask(mode);
      h.handle({ AiFinished: { id: ai.run!.id, result: { Ok: reply({ text: `re ${text}` }) } } });
    };
    say("Chat", "one");
    say("Generate", "other");
    h.take();
    say("Chat", "two");
    expect(asked(h).task).toEqual({
      Chat: {
        history: [
          { role: "User", content: "one" },
          { role: "Assistant", content: "re one" },
        ],
        question: "two",
      },
    });
    ai.clearChat();
    expect(ai.chat).toEqual([]);
    expect(ai.run).toBeNull();
  });

  it("previews the same request without starting a run", () => {
    const { h, ai } = ready();
    ai.input = "q";
    ai.showPreview("Generate");
    expect(names(h.take())).toEqual(["AiPreview"]);
    expect(ai.run).toBeNull();
    expect(ai.input).toBe("q");
  });

  it("resets the model with the provider, and forgets a typed key at once", () => {
    const { h, ai } = ready();
    ai.selectProvider("openai");
    expect(ai.settings).toEqual({ provider: "openai", model: null });
    expect(names(h.take())).toEqual(["ListModels", "LoadApiKeyStatus", "SaveAiSettings"]);
    ai.apiKeyInput = "  sk-secret ";
    ai.saveKey();
    expect(ai.apiKeyInput).toBe("");
    expect(h.take()).toEqual([{ SaveApiKey: { provider: "openai", key: "sk-secret" } }]);
    h.handle({ ApiKeyStatus: { provider: "openai", set: true } });
    h.handle({ Models: { provider: "openai", result: { Ok: [{ id: "g", display_name: "G" }] } } });
    ai.selectModel("g");
    expect(ai.ready()).toEqual({ provider: "openai", model: "g" });
    expect(names(h.take())).toEqual(["SaveAiSettings"]);
  });

  it("ranks the safety badge by the most dangerous statement", () => {
    expect(overallKind(["Read", "Ddl", "Write"])).toBe("Ddl");
    expect(overallKind(["Unknown", "Admin"])).toBe("Unknown");
    expect(overallKind([])).toBeNull();
  });
});

const on: InlineSettings = { enabled: true, provider: "ollama", model: "m" };

function typing(settings: InlineSettings, of = profile(), text = "SELECT * FROM ") {
  const c = connected(setup(), of);
  c.h.w.setText(c.tab, text);
  const inline = useInline();
  c.h.handle({ InlineSettings: { Ok: settings } });
  c.h.take();
  const tick = (now: number, cursor = c.h.w.tab(c.tab)!.text.length, focused = true, popup = false) =>
    inline.tick(now, c.tab, cursor, focused, popup);
  return { ...c, inline, tick };
}

const suggestion = (text: string) => ({
  suggestion: {
    range: { start: 0, end: 0 },
    text,
    kind: "Inline" as const,
    source: "Llm" as const,
    detail: null,
    label: null,
    matches: [],
    doc: null,
    placeholders: [],
    exact: false,
  },
  safety: null,
});

describe("inline suggestions", () => {
  it("send nothing while off, or without a provider or model", () => {
    for (const settings of [
      { enabled: false, provider: null, model: null },
      { ...on, enabled: false },
      { enabled: true, provider: null, model: null },
    ]) {
      const { h, tick } = typing(settings);
      for (let i = 0; i < 20; i++) tick(i * 300);
      expect(h.take().filter((c) => names([c])[0] !== "ListModels")).toEqual([]);
    }
  });

  it("request after the quiet period, with the cursor in bytes", () => {
    const { h, session, tick } = typing(on, profile(), "-- é\nSELECT ");
    expect(tick(0)).toBe(DEBOUNCE_MS);
    expect(tick(100)).toBe(DEBOUNCE_MS - 100);
    expect(h.take()).toEqual([]);
    tick(400);
    tick(500);
    expect(named(h.take(), "InlineSuggest")).toEqual([
      { id: 1, session, text: "-- é\nSELECT ", cursor: 13 },
    ]);
  });

  it("cancel on typing, hide the suggestion and drop a late answer", () => {
    const { h, tab, inline, tick } = typing(on);
    tick(0);
    tick(400);
    h.handle({ InlineText: { id: 1, completion: suggestion("customers") } });
    expect(inline.ghostFor(tab, 14)?.text).toBe("customers");
    h.w.setText(tab, "SELECT * FROM c");
    h.take();
    tick(500);
    expect(h.take()).toEqual([{ InlineCancel: 1 }]);
    h.handle({ InlineText: { id: 1, completion: suggestion("stale") } });
    expect(inline.ghostFor(tab, 15)).toBeNull();
  });

  it("follow the connection's override", () => {
    const off = profile();
    off.options.inline_ai = "off";
    const a = typing(on, off);
    a.tick(0);
    a.tick(400);
    expect(a.h.take()).toEqual([]);
    const forced = profile();
    forced.options.inline_ai = "on";
    const b = typing({ ...on, enabled: false }, forced);
    b.tick(0);
    b.tick(400);
    expect(names(b.h.take())).toContain("InlineSuggest");
  });

  it("stay quiet without focus, under the popup and before text on the line", () => {
    const { h, tick } = typing(on);
    tick(0, 14, false);
    tick(400, 14, false);
    tick(500, 14, true, true);
    tick(900, 14, true, true);
    tick(1000, 3);
    tick(1400, 3);
    expect(h.take()).toEqual([]);
    expect(eligible("select  from x", 7)).toBe(false);
    expect(eligible("  \n", 2)).toBe(false);
    expect(eligible("select \nfrom x", 7)).toBe(true);
    // The popup opening cancels what runs.
    tick(2000);
    tick(2400);
    h.take();
    tick(2500, 14, true, true);
    expect(names(h.take())).toEqual(["InlineCancel"]);
  });

  it("put the accepted text into the editor and run nothing", () => {
    const { h, tab, inline, tick } = typing(on);
    tick(0);
    tick(400);
    h.handle({ InlineText: { id: 1, completion: suggestion("customers") } });
    h.handle({ InlineDone: { id: 1, error: null } });
    h.take();
    expect(inline.accept(tab, 13)).toBeNull();
    expect(inline.accept(tab, 14)).toBe(23);
    expect(h.w.tab(tab)!.text).toBe("SELECT * FROM customers");
    expect(h.take()).toEqual([]);
  });

  it("cancel what runs when switched off, and remember failures", () => {
    const { h, inline, tick } = typing(on);
    tick(0);
    tick(400);
    h.handle({ InlineDone: { id: 1, error: "no model" } });
    expect(inline.error).toBe("no model");
    tick(500, 13);
    tick(900, 13);
    h.take();
    inline.setEnabled(false);
    expect(h.take()).toEqual([{ InlineCancel: 2 }, { SaveInlineSettings: { ...on, enabled: false } }]);
  });
});

describe("command palette", () => {
  it("lists nothing until opened, and filters by every word", () => {
    connected();
    const palette = usePalette();
    expect(palette.items).toEqual([]);
    palette.open();
    palette.setQuery("THEME dark");
    expect(palette.items.map((i) => i.title)).toEqual(["Theme: dark"]);
  });

  it("wraps the highlight, resets it on a new query and runs what is highlighted", () => {
    const { h } = connected();
    const palette = usePalette();
    palette.open();
    palette.move(-1);
    expect(palette.state!.selected).toBe(palette.items.length - 1);
    palette.setQuery("explorer");
    expect(palette.state!.selected).toBe(0);
    const before = h.layout.prefs.explorer;
    palette.accept();
    expect(h.layout.prefs.explorer).toBe(!before);
    expect(palette.state).toBeNull();
    expect(names(h.take())).toEqual(["SaveUiPrefs"]);
  });

  it("offers tables for a query only, and opens an unexecuted SELECT", () => {
    const { h, tab } = ready();
    const palette = usePalette();
    palette.open();
    expect(palette.items.some((i) => i.section === "Tables")).toBe(false);
    palette.setQuery("custom");
    const found = palette.items.filter((i) => i.section === "Tables");
    expect(found.map((i) => i.title)).toEqual(["customers"]);
    h.take();
    palette.accept(found[0]);
    expect(h.w.tab(tab)!.text).toContain("customers");
    expect(names(h.take())).not.toContain("Execute");
  });
});

const press = (combo: Partial<KeyCombo> & { key: string; code?: string }) =>
  ({
    key: combo.key,
    code: combo.code ?? "",
    ctrlKey: !!combo.command,
    metaKey: false,
    altKey: !!combo.alt,
    shiftKey: !!combo.shift,
  }) as KeyboardEvent;

describe("keyboard shortcuts", () => {
  it("have a default for every action, none of which a browser keeps", () => {
    for (const [action] of ACTIONS) {
      expect(DEFAULTS[action].length, action).toBeGreaterThan(0);
      for (const k of DEFAULTS[action]) {
        expect(reserved(k), action).toBe(false);
        // Ctrl+digits switch a browser's tabs.
        expect(k.command && /^\d$/.test(k.key), action).toBe(false);
      }
    }
  });

  it("take the server's bindings over the defaults", () => {
    const h = setup();
    const r: KeyCombo = { command: true, alt: false, shift: false, key: "R" };
    h.server.welcome = {
      ...h.server.welcome!,
      keys: {
        overrides: [
          { action: "run_query", shortcuts: [r] },
          { action: "export_data", shortcuts: [] },
        ],
        problems: ["keys.x: no such action."],
      },
    };
    const keys = useKeys();
    expect(keys.hint("run_query")).toBe("Ctrl+R");
    expect(keys.hint("export_data")).toBeNull();
    expect(keys.changed("run_query")).toBe(true);
    expect(keys.hint("save_query")).toBe("Ctrl+S");
    expect(keys.actionOf(press({ key: "r", command: true }))).toBe("run_query");
    expect(keys.actionOf(press({ key: "Enter", code: "Enter", command: true }))).toBeNull();
    expect(keys.problems).toHaveLength(1);
  });

  it("read digits and letters by what was pressed", () => {
    expect(keyName({ key: "!", code: "Digit1" })).toBe("1");
    expect(keyName({ key: "ArrowUp", code: "ArrowUp" })).toBe("Up");
    expect(keyName({ key: " ", code: "Space" })).toBe("Space");
    expect(keyName({ key: "˙", code: "KeyH" })).toBe("H");
    // A layout that moves letters: the letter counts.
    expect(keyName({ key: "a", code: "KeyQ" })).toBe("A");
    expect(matchesCombo(DEFAULTS.toggle_explorer[0]!, press({ key: "!", code: "Digit1", alt: true, shift: true }), false)).toBe(true);
    expect(formatCombo(DEFAULTS.export_data[0]!, false)).toBe("Ctrl+Shift+E");
    expect(formatCombo(DEFAULTS.export_data[0]!, true)).toBe("Shift+Cmd+E");
    expect(reserved({ command: true, alt: false, shift: false, key: "W" })).toBe(true);
  });
});
