import type { StreamParser } from "@codemirror/language";

type Loader = () => Promise<StreamParser<unknown>>;

/** CodeMirror legacy modes by file extension, loaded on demand. */
const MODES: Record<string, Loader> = {
  js: () =>
    import("@codemirror/legacy-modes/mode/javascript").then(
      (m) => m.javascript,
    ),
  ts: () =>
    import("@codemirror/legacy-modes/mode/javascript").then(
      (m) => m.typescript,
    ),
  json: () =>
    import("@codemirror/legacy-modes/mode/javascript").then((m) => m.json),
  py: () =>
    import("@codemirror/legacy-modes/mode/python").then((m) => m.python),
  rb: () => import("@codemirror/legacy-modes/mode/ruby").then((m) => m.ruby),
  rs: () => import("@codemirror/legacy-modes/mode/rust").then((m) => m.rust),
  go: () => import("@codemirror/legacy-modes/mode/go").then((m) => m.go),
  c: () => import("@codemirror/legacy-modes/mode/clike").then((m) => m.c),
  cpp: () => import("@codemirror/legacy-modes/mode/clike").then((m) => m.cpp),
  java: () => import("@codemirror/legacy-modes/mode/clike").then((m) => m.java),
  kt: () => import("@codemirror/legacy-modes/mode/clike").then((m) => m.kotlin),
  cs: () => import("@codemirror/legacy-modes/mode/clike").then((m) => m.csharp),
  sh: () => import("@codemirror/legacy-modes/mode/shell").then((m) => m.shell),
  yaml: () => import("@codemirror/legacy-modes/mode/yaml").then((m) => m.yaml),
  toml: () => import("@codemirror/legacy-modes/mode/toml").then((m) => m.toml),
  css: () => import("@codemirror/legacy-modes/mode/css").then((m) => m.css),
  html: () => import("@codemirror/legacy-modes/mode/xml").then((m) => m.html),
  xml: () => import("@codemirror/legacy-modes/mode/xml").then((m) => m.xml),
  sql: () =>
    import("@codemirror/legacy-modes/mode/sql").then((m) => m.standardSQL),
  dockerfile: () =>
    import("@codemirror/legacy-modes/mode/dockerfile").then(
      (m) => m.dockerFile,
    ),
  lua: () => import("@codemirror/legacy-modes/mode/lua").then((m) => m.lua),
  diff: () => import("@codemirror/legacy-modes/mode/diff").then((m) => m.diff),
  ps1: () =>
    import("@codemirror/legacy-modes/mode/powershell").then(
      (m) => m.powerShell,
    ),
  swift: () =>
    import("@codemirror/legacy-modes/mode/swift").then((m) => m.swift),
  properties: () =>
    import("@codemirror/legacy-modes/mode/properties").then(
      (m) => m.properties,
    ),
};

const ALIASES: Record<string, string> = {
  mjs: "js",
  cjs: "js",
  jsx: "js",
  tsx: "ts",
  mts: "ts",
  cts: "ts",
  yml: "yaml",
  bash: "sh",
  zsh: "sh",
  h: "c",
  hpp: "cpp",
  cc: "cpp",
  cxx: "cpp",
  htm: "html",
  svg: "xml",
  scss: "css",
  less: "css",
  patch: "diff",
  ini: "properties",
  env: "properties",
};

/** The language key for a file name, or undefined for plain text. */
export function languageOf(path: string) {
  const name = (path.split("/").at(-1) ?? "").toLowerCase();
  if (name === "dockerfile" || name.startsWith("dockerfile."))
    return "dockerfile";
  if (name === "makefile") return undefined;
  const dot = name.lastIndexOf(".");
  if (dot < 0) return undefined;
  const ext = name.slice(dot + 1);
  const key = Object.hasOwn(ALIASES, ext) ? ALIASES[ext] : ext;
  return Object.hasOwn(MODES, key) ? key : undefined;
}

export function loadLanguage(key: string | undefined) {
  return key && Object.hasOwn(MODES, key) ? MODES[key]() : undefined;
}
