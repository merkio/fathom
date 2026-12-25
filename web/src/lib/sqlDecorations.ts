// CodeMirror marks computed outside it: colours from `sql-wasm`, underlines and snippet stops.
import { RangeSetBuilder, StateEffect, StateField } from "@codemirror/state";
import { Decoration, EditorView, type DecorationSet } from "@codemirror/view";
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
