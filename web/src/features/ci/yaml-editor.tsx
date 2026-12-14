"use client";
import { useEffect, useImperativeHandle, useRef, type Ref } from "react";
import { EditorState, Compartment } from "@codemirror/state";
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import {
  defaultKeymap,
  history,
  historyKeymap,
  indentWithTab,
} from "@codemirror/commands";
import {
  bracketMatching,
  foldGutter,
  HighlightStyle,
  indentOnInput,
  indentUnit,
  syntaxHighlighting,
} from "@codemirror/language";
import { yaml } from "@codemirror/lang-yaml";
import { lintGutter, setDiagnostics, type Diagnostic } from "@codemirror/lint";
import { tags } from "@lezer/highlight";
import type { EditorDiagnostic } from "./lint";

export type YamlEditorHandle = {
  goto: (line: number, column?: number) => void;
};

/** Token colours through CSS classes (`cm-yaml-*` in globals.css), so both themes stay readable. */
const highlight = HighlightStyle.define([
  {
    tag: [tags.propertyName, tags.definition(tags.propertyName)],
    class: "cm-yaml-key",
  },
  { tag: [tags.string, tags.special(tags.string)], class: "cm-yaml-string" },
  {
    tag: [tags.number, tags.bool, tags.null, tags.atom],
    class: "cm-yaml-atom",
  },
  { tag: [tags.comment, tags.lineComment], class: "cm-yaml-comment" },
  { tag: [tags.labelName, tags.typeName, tags.meta], class: "cm-yaml-meta" },
  {
    tag: [tags.punctuation, tags.separator, tags.squareBracket, tags.brace],
    class: "cm-yaml-punctuation",
  },
]);

const theme = EditorView.theme({
  "&": {
    backgroundColor: "var(--panel)",
    color: "inherit",
    fontSize: "13px",
    height: "100%",
  },
  ".cm-content": {
    fontFamily: "var(--font-mono)",
    caretColor: "var(--accent)",
  },
  ".cm-scroller": { fontFamily: "var(--font-mono)", lineHeight: "1.5" },
  ".cm-gutters": {
    backgroundColor: "var(--panel)",
    color: "var(--muted)",
    borderRight: "1px solid var(--line)",
  },
  ".cm-activeLine": {
    backgroundColor: "color-mix(in oklab, var(--accent) 7%, transparent)",
  },
  ".cm-activeLineGutter": {
    backgroundColor: "color-mix(in oklab, var(--accent) 12%, transparent)",
  },
  "&.cm-focused": { outline: "2px solid var(--accent)", outlineOffset: "-2px" },
  ".cm-cursor": { borderLeftColor: "var(--accent)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground": {
    backgroundColor:
      "color-mix(in oklab, var(--accent) 25%, transparent) !important",
  },
});

/**
 * The CodeMirror 6 YAML editor (FRONTEND.md): line numbers, two-space
 * indentation, Tab indents (Esc then Tab leaves the editor), undo history
 * and lint diagnostics in the gutter.
 */
export default function YamlEditor({
  value,
  onChange,
  diagnostics,
  label,
  readOnly = false,
  handle,
}: {
  value: string;
  onChange?: (value: string) => void;
  diagnostics?: EditorDiagnostic[];
  label: string;
  readOnly?: boolean;
  handle?: Ref<YamlEditorHandle>;
}) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView>(null);
  const change = useRef(onChange);
  const editable = useRef(new Compartment());
  useEffect(() => {
    change.current = onChange;
  });
  useEffect(() => {
    if (!host.current) return;
    const editor = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          highlightActiveLineGutter(),
          foldGutter(),
          lintGutter(),
          history(),
          drawSelection(),
          indentOnInput(),
          bracketMatching(),
          highlightActiveLine(),
          indentUnit.of("  "),
          EditorState.tabSize.of(2),
          yaml(),
          syntaxHighlighting(highlight),
          keymap.of([...defaultKeymap, ...historyKeymap, indentWithTab]),
          editable.current.of([
            EditorState.readOnly.of(readOnly),
            EditorView.editable.of(!readOnly),
          ]),
          EditorView.contentAttributes.of({
            "aria-label": label,
            "aria-multiline": "true",
          }),
          EditorView.updateListener.of((update) => {
            if (update.docChanged)
              change.current?.(update.state.doc.toString());
          }),
          theme,
        ],
      }),
    });
    view.current = editor;
    return () => {
      editor.destroy();
      view.current = null;
    };
    // The editor is created once; later `value` changes are applied below.
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const editor = view.current;
    if (!editor) return;
    const current = editor.state.doc.toString();
    if (current !== value)
      editor.dispatch({
        changes: { from: 0, to: current.length, insert: value },
      });
  }, [value]);

  useEffect(() => {
    view.current?.dispatch({
      effects: editable.current.reconfigure([
        EditorState.readOnly.of(readOnly),
        EditorView.editable.of(!readOnly),
      ]),
    });
  }, [readOnly]);

  useEffect(() => {
    const editor = view.current;
    if (!editor) return;
    const length = editor.state.doc.length;
    const list: Diagnostic[] = (diagnostics ?? []).map((item) => ({
      from: Math.min(item.from, length),
      to: Math.min(item.to, length),
      severity: item.severity,
      message: item.message,
    }));
    editor.dispatch(setDiagnostics(editor.state, list));
  }, [diagnostics]);

  useImperativeHandle(handle, () => ({
    goto: (line: number, column = 1) => {
      const editor = view.current;
      if (!editor) return;
      const target = editor.state.doc.line(
        Math.min(Math.max(line, 1), editor.state.doc.lines),
      );
      const position = Math.min(
        target.from + Math.max(column - 1, 0),
        target.to,
      );
      editor.dispatch({
        selection: { anchor: position },
        effects: EditorView.scrollIntoView(position, { y: "center" }),
      });
      editor.focus();
    },
  }));

  return (
    <div
      ref={host}
      data-testid="yaml-editor"
      className="h-full min-h-0 overflow-hidden"
    />
  );
}
