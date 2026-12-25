// CodeMirror marks computed outside it: colours from `sql-wasm`, underlines and snippet stops.
import { RangeSetBuilder, StateEffect, StateField } from "@codemirror/state";
import { Decoration, EditorView, WidgetType, type DecorationSet } from "@codemirror/view";
import type { Diagnostic, HighlightSpan } from "@protocol";

export interface Marks {
  diagnostics: Diagnostic[];
  stops: { start: number; end: number }[];
}

export const setMarks = StateEffect.define<Marks>();

const classes: Record<HighlightSpan["class"], Decoration | null> = {
  Keyword: Decoration.mark({ class: "sql-keyword" }),
  Function: Decoration.mark({ class: "sql-function" }),
  String: Decoration.mark({ class: "sql-string" }),
  Number: Decoration.mark({ class: "sql-number" }),
  Comment: Decoration.mark({ class: "sql-comment" }),
  Identifier: null,
  Punctuation: null,
};

export function highlighting(highlight: (sql: string) => HighlightSpan[]) {
  const build = (sql: string): DecorationSet => {
    const builder = new RangeSetBuilder<Decoration>();
    for (const span of highlight(sql)) {
      const mark = classes[span.class];
      if (mark && span.range.end > span.range.start) builder.add(span.range.start, span.range.end, mark);
    }
    return builder.finish();
  };
  return StateField.define<DecorationSet>({
    create: (state) => build(state.doc.toString()),
    update: (marks, tr) => (tr.docChanged ? build(tr.newDoc.toString()) : marks),
    provide: (field) => EditorView.decorations.from(field),
  });
}

export const marks = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(current, tr) {
    let next = current.map(tr.changes);
    for (const effect of tr.effects) {
      if (!effect.is(setMarks)) continue;
      const length = tr.newDoc.length;
      const found = [
        ...effect.value.diagnostics.map((d) => ({
          from: d.range.start,
          to: d.range.end,
          mark: Decoration.mark({
            class: "sql-unknown",
            attributes: {
              title: d.suggestions.length
                ? `${d.message}\nDid you mean: ${d.suggestions.join(", ")}?`
                : d.message,
            },
          }),
        })),
        ...effect.value.stops.map((s) => ({
          from: s.start,
          to: s.end,
          mark: Decoration.mark({ class: "sql-stop" }),
        })),
      ].filter((m) => m.from < m.to && m.to <= length);
      next = Decoration.set(
        found.map((m) => m.mark.range(m.from, m.to)),
        true,
      );
    }
    return next;
  },
  provide: (field) => EditorView.decorations.from(field),
});

/** The inline suggestion to draw, after the cursor it was made for. */
export const setGhost = StateEffect.define<{ at: number; text: string } | null>();

class GhostText extends WidgetType {
  constructor(readonly text: string) {
    super();
  }

  override eq(other: GhostText): boolean {
    return other.text === this.text;
  }

  override toDOM(): HTMLElement {
    const span = document.createElement("span");
    span.className = "sql-ghost";
    span.textContent = this.text;
    return span;
  }
}

export const ghost = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(current, tr) {
    // Typing or moving makes it stale at once.
    let next = tr.docChanged || tr.selection ? Decoration.none : current;
    for (const effect of tr.effects) {
      if (!effect.is(setGhost)) continue;
      const found = effect.value;
      next =
        found && found.at <= tr.newDoc.length
          ? Decoration.set([Decoration.widget({ widget: new GhostText(found.text), side: 1 }).range(found.at)])
          : Decoration.none;
    }
    return next;
  },
  provide: (field) => EditorView.decorations.from(field),
});
