/**
 * Keyboard shortcuts: the pure part. Pages declare shortcuts (`useShortcuts`
 * in ./provider); one window listener feeds keys through a `SequenceMatcher`.
 * GitLab-style single keys (`e`, `?`) and two-key sequences (`g i`).
 */

/** Groups in the help dialog, in display order. */
export const SHORTCUT_GROUPS = [
  "Global",
  "Navigation",
  "Project",
  "Group",
  "Issues and merge requests",
  "Merge request changes",
  "Repository",
  "Wiki",
] as const;
export type ShortcutGroup = (typeof SHORTCUT_GROUPS)[number];

export type Shortcut = {
  /** Space-separated keys as `KeyboardEvent.key` reports them: `?`, `g i`. */
  keys: string;
  description: string;
  group: ShortcutGroup;
  run: () => void;
};

export const parseKeys = (keys: string) => keys.trim().split(/\s+/);

/**
 * Whether keys typed into `target` are text: inputs, text areas, selects,
 * editable content and code editors never trigger shortcuts.
 */
export function isTypingTarget(target: EventTarget | null) {
  if (!target || typeof (target as Element).closest !== "function")
    return false;
  const element = target as Element;
  if (
    element.closest(
      'input,textarea,select,[contenteditable]:not([contenteditable="false"]),[role="textbox"],[role="combobox"],.cm-editor',
    )
  )
    return true;
  // jsdom does not implement isContentEditable; browsers do.
  return Boolean((element as Partial<HTMLElement>).isContentEditable);
}

type Key = Pick<
  KeyboardEvent,
  "key" | "ctrlKey" | "metaKey" | "altKey" | "isComposing" | "repeat"
>;

/**
 * Keys with Ctrl, ⌘ or Alt belong to the browser and the system (Shift is
 * part of keys like `?` and `]`), as do held and IME-composed keys.
 */
export const ignoredKey = (event: Key) =>
  event.ctrlKey ||
  event.metaKey ||
  event.altKey ||
  event.isComposing ||
  event.repeat ||
  event.key === "Shift" ||
  event.key === "Dead";

/** How long the second key of a sequence may wait for the first. */
export const SEQUENCE_TIMEOUT = 1000;

/**
 * Matches keys against the registered shortcuts. On a conflict the shortcut
 * registered last wins, so a page can override a global one.
 */
export class SequenceMatcher {
  private pending: string[] = [];
  private at = 0;

  constructor(private readonly timeout = SEQUENCE_TIMEOUT) {}

  reset() {
    this.pending = [];
  }

  /**
   * Feeds one key. Returns the shortcut to run, `"pending"` when the key
   * starts a sequence, or `undefined`.
   */
  feed(
    key: string,
    now: number,
    shortcuts: readonly Shortcut[],
  ): Shortcut | "pending" | undefined {
    if (now - this.at > this.timeout) this.pending = [];
    this.at = now;
    const attempt = (sequence: string[]) => {
      let exact: Shortcut | undefined;
      let prefix = false;
      for (const shortcut of shortcuts) {
        const keys = parseKeys(shortcut.keys);
        if (keys.length < sequence.length) continue;
        if (!sequence.every((k, i) => keys[i] === k)) continue;
        if (keys.length === sequence.length) exact = shortcut;
        else prefix = true;
      }
      return { exact, prefix };
    };
    for (const sequence of this.pending.length
      ? [[...this.pending, key], [key]]
      : [[key]]) {
      const { exact, prefix } = attempt(sequence);
      if (exact) {
        this.pending = [];
        return exact;
      }
      if (prefix) {
        this.pending = sequence;
        return "pending";
      }
    }
    this.pending = [];
    return undefined;
  }
}

/** Shortcuts for the help dialog, grouped, one entry per key combination. */
export function groupShortcuts(shortcuts: readonly Shortcut[]) {
  const byKeys = new Map<string, Shortcut>();
  for (const shortcut of shortcuts)
    byKeys.set(parseKeys(shortcut.keys).join(" "), shortcut);
  const winners = [...byKeys.values()];
  return SHORTCUT_GROUPS.map((group) => ({
    group,
    shortcuts: winners.filter((shortcut) => shortcut.group === group),
  })).filter((entry) => entry.shortcuts.length > 0);
}
