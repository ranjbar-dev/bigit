import { createHighlighterCore } from "shiki/core";
import { createJavaScriptRegexEngine } from "shiki/engine/javascript";
const languages = {
  rs: () => import("@shikijs/langs/rust"),
  ts: () => import("@shikijs/langs/typescript"),
  tsx: () => import("@shikijs/langs/tsx"),
  js: () => import("@shikijs/langs/javascript"),
  jsx: () => import("@shikijs/langs/jsx"),
  json: () => import("@shikijs/langs/json"),
  py: () => import("@shikijs/langs/python"),
  rb: () => import("@shikijs/langs/ruby"),
  sql: () => import("@shikijs/langs/sql"),
  java: () => import("@shikijs/langs/java"),
  c: () => import("@shikijs/langs/c"),
  cpp: () => import("@shikijs/langs/cpp"),
  go: () => import("@shikijs/langs/go"),
  html: () => import("@shikijs/langs/html"),
  css: () => import("@shikijs/langs/css"),
  sh: () => import("@shikijs/langs/shellscript"),
  yaml: () => import("@shikijs/langs/yaml"),
  toml: () => import("@shikijs/langs/toml"),
  md: () => import("@shikijs/langs/markdown"),
  dockerfile: () => import("@shikijs/langs/docker"),
};
const aliases: Record<string, string> = {
  yml: "yaml",
  bash: "sh",
  mjs: "js",
  cjs: "js",
  h: "c",
  hpp: "cpp",
  markdown: "md",
};
// GitHub's high-contrast themes: every token colour meets WCAG AA (4.5:1) on
// the panel and on the added/removed line tints of diffs, in both themes
// (github-light's orange and github-dark's comments do not).
const highlighter = createHighlighterCore({
  engine: createJavaScriptRegexEngine(),
  themes: [
    import("@shikijs/themes/github-light-high-contrast"),
    import("@shikijs/themes/github-dark-high-contrast"),
  ],
});
export async function highlight(path: string, text: string, dark: boolean) {
  const ext = path.toLowerCase().split(/[./]/).at(-1) ?? "";
  const key = Object.hasOwn(aliases, ext) ? aliases[ext] : ext;
  if (!Object.hasOwn(languages, key)) return null;
  const language = await languages[key as keyof typeof languages]();
  const engine = await highlighter;
  await engine.loadLanguage(language);
  return engine.codeToTokens(text, {
    lang: language.default[0].name,
    theme: dark ? "github-dark-high-contrast" : "github-light-high-contrast",
  }).tokens;
}
