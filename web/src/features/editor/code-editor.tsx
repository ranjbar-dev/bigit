"use client";
import { useEffect, useRef } from "react";
import { Compartment, EditorState } from "@codemirror/state";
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
  HighlightStyle,
  indentOnInput,
  StreamLanguage,
  syntaxHighlighting,
} from "@codemirror/language";
import { tags } from "@lezer/highlight";
import { languageOf, loadLanguage } from "./languages";

/** Token colours through the editor classes in globals.css (both themes). */
const highlight = HighlightStyle.define([
  {
    tag: [tags.keyword, tags.operatorKeyword, tags.controlKeyword],
    class: "cm-yaml-key",
  },
  {
    tag: [tags.propertyName, tags.attributeName, tags.tagName],
    class: "cm-yaml-key",
  },
  {
    tag: [tags.string, tags.special(tags.string), tags.regexp],
    class: "cm-yaml-string",
  },
  {
    tag: [tags.number, tags.bool, tags.null, tags.atom],
    class: "cm-yaml-atom",
  },
  {
    tag: [tags.comment, tags.lineComment, tags.blockComment],
    class: "cm-yaml-comment",
  },
  {
    tag: [
      tags.typeName,
      tags.className,
      tags.meta,
      tags.definition(tags.variableName),
    ],
    class: "cm-yaml-meta",
  },
  {
    tag: [tags.punctuation, tags.bracket, tags.operator],
    class: "cm-yaml-punctuation",
  },
  { tag: tags.inserted, class: "cm-yaml-string" },
  { tag: tags.deleted, class: "cm-yaml-atom" },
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
 * A CodeMirror 6 editor for one file (FRONTEND.md): line numbers, undo
 * history, Tab indents (Esc then Tab leaves the editor) and syntax colours
 * chosen by the file name's extension.
 */
export default function CodeEditor({
  value,
  onChange,
  path,
  label,
  readOnly = false,
}: {
  value: string;
  onChange?: (value: string) => void;
  path: string;
  label: string;
  readOnly?: boolean;
}) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView>(null);
  const change = useRef(onChange);
  const language = useRef(new Compartment());
  const editable = useRef(new Compartment());
  const labelling = useRef(new Compartment());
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
          history(),
          drawSelection(),
          indentOnInput(),
          bracketMatching(),
          highlightActiveLine(),
          syntaxHighlighting(highlight),
          keymap.of([...defaultKeymap, ...historyKeymap, indentWithTab]),
          language.current.of([]),
          editable.current.of([
            EditorState.readOnly.of(readOnly),
            EditorView.editable.of(!readOnly),
          ]),
          labelling.current.of(
            EditorView.contentAttributes.of({
              "aria-label": label,
              "aria-multiline": "true",
            }),
          ),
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
    // The editor is created once; later changes are applied below.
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
      effects: [
        editable.current.reconfigure([
          EditorState.readOnly.of(readOnly),
          EditorView.editable.of(!readOnly),
        ]),
        labelling.current.reconfigure(
          EditorView.contentAttributes.of({
            "aria-label": label,
            "aria-multiline": "true",
          }),
        ),
      ],
    });
  }, [readOnly, label]);

  const key = languageOf(path);
  useEffect(() => {
    let cancelled = false;
    const loading = loadLanguage(key);
    if (!loading) {
      view.current?.dispatch({ effects: language.current.reconfigure([]) });
      return;
    }
    void loading.then((parser) => {
      if (!cancelled)
        view.current?.dispatch({
          effects: language.current.reconfigure(StreamLanguage.define(parser)),
        });
    });
    return () => {
      cancelled = true;
    };
  }, [key]);

  return (
    <div
      ref={host}
      data-testid="code-editor"
      data-language={key ?? "text"}
      className="h-full min-h-0 overflow-hidden"
    />
  );
}
