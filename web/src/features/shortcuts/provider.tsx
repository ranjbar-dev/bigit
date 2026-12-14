"use client";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import Link from "next/link";
import * as Dialog from "@radix-ui/react-dialog";
import { X } from "lucide-react";
import {
  groupShortcuts,
  ignoredKey,
  isTypingTarget,
  parseKeys,
  SequenceMatcher,
  type Shortcut,
} from "./registry";

type Registry = {
  register: (id: number, shortcuts: Shortcut[]) => void;
  unregister: (id: number) => void;
  openHelp: () => void;
};

const ShortcutsContext = createContext<Registry | null>(null);

/** Dialogs and menus own the keyboard while they are open. */
function overlayOpen() {
  return !!document.querySelector(
    '[role="dialog"][data-state="open"],[role="alertdialog"][data-state="open"],[role="menu"][data-state="open"]',
  );
}

/**
 * Owns the one keydown listener and the help dialog (`?`). Pages add their
 * shortcuts with `useShortcuts`; the dialog lists what applies to the page.
 */
export function ShortcutsProvider({ children }: { children: ReactNode }) {
  const registrations = useRef(new Map<number, Shortcut[]>());
  // A snapshot for the help dialog; the listener reads the ref.
  const [registered, setRegistered] = useState<Shortcut[]>([]);
  const [help, setHelp] = useState(false);
  const openHelp = useCallback(() => {
    setHelp(true);
  }, []);
  const registry = useMemo<Registry>(
    () => ({
      register: (id, shortcuts) => {
        registrations.current.set(id, shortcuts);
        setRegistered([...registrations.current.values()].flat());
      },
      unregister: (id) => {
        registrations.current.delete(id);
        setRegistered([...registrations.current.values()].flat());
      },
      openHelp,
    }),
    [openHelp],
  );
  const own = useMemo<Shortcut[]>(
    () => [
      {
        keys: "?",
        description: "Show keyboard shortcuts",
        group: "Global",
        run: openHelp,
      },
    ],
    [openHelp],
  );
  const all = useCallback(
    () => [own, ...registrations.current.values()].flat(),
    [own],
  );
  useEffect(() => {
    const matcher = new SequenceMatcher();
    function onKey(event: KeyboardEvent) {
      if (event.defaultPrevented || ignoredKey(event)) return;
      if (isTypingTarget(event.target) || overlayOpen()) {
        matcher.reset();
        return;
      }
      const match = matcher.feed(event.key, Date.now(), all());
      if (match && match !== "pending") {
        event.preventDefault();
        match.run();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [all]);
  return (
    <ShortcutsContext.Provider value={registry}>
      {children}
      <HelpDialog
        open={help}
        onOpenChange={setHelp}
        shortcuts={[...own, ...registered]}
      />
    </ShortcutsContext.Provider>
  );
}

let next = 0;

/**
 * Declares shortcuts while the calling component is mounted. `run` always
 * sees the latest render; the list re-registers only when its keys change.
 */
export function useShortcuts(shortcuts: Shortcut[]) {
  const registry = useContext(ShortcutsContext);
  const latest = useRef(shortcuts);
  useEffect(() => {
    latest.current = shortcuts;
  });
  const [id] = useState(() => ++next);
  const signature = shortcuts
    .map((s) => s.keys + "\u0000" + s.group + "\u0000" + s.description)
    .join("\u0001");
  useEffect(() => {
    if (!registry) return;
    const items = signature
      ? signature.split("\u0001").map((entry, index): Shortcut => {
          const [keys = "", group, description = ""] = entry.split("\u0000");
          return {
            keys,
            description,
            group: group as Shortcut["group"],
            run: () => {
              latest.current[index]?.run();
            },
          };
        })
      : [];
    registry.register(id, items);
    return () => {
      registry.unregister(id);
    };
  }, [registry, id, signature]);
}

/** Opens the help dialog, or `undefined` outside the provider. */
export function useShortcutsHelp() {
  return useContext(ShortcutsContext)?.openHelp;
}

/** One row per action: shortcuts with the same description are alternatives. */
function alternatives(items: readonly Shortcut[]) {
  const rows = new Map<string, string[]>();
  for (const { description, keys } of items)
    rows.set(description, [...(rows.get(description) ?? []), keys]);
  return [...rows];
}

function Keys({ keys }: { keys: string }) {
  const parts = parseKeys(keys);
  return (
    <span className="flex shrink-0 items-center gap-1">
      {parts.map((key, index) => (
        <span key={index} className="flex items-center gap-1">
          {index > 0 && <span className="text-xs text-muted">then</span>}
          <kbd className="min-w-6 rounded border border-line bg-zinc-50 px-1.5 py-0.5 text-center font-mono text-xs dark:bg-zinc-800">
            {key}
          </kbd>
        </span>
      ))}
    </span>
  );
}

function HelpDialog({
  open,
  onOpenChange,
  shortcuts,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  shortcuts: Shortcut[];
}) {
  const groups = groupShortcuts(shortcuts);
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[85dvh] w-[min(94vw,44rem)] -translate-x-1/2 -translate-y-1/2 content-start gap-4 overflow-y-auto rounded-xl border border-line bg-panel p-5 shadow-xl sm:p-6">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold">
              Keyboard shortcuts
            </Dialog.Title>
            <Dialog.Close
              aria-label="Close"
              className="grid size-8 cursor-pointer place-items-center rounded-md hover:bg-zinc-100 dark:hover:bg-zinc-800"
            >
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-sm text-muted">
            Shortcuts for this page. They don’t work while you type in a text
            field.{" "}
            <Link
              href="/-/help/keyboard-shortcuts"
              className="font-medium text-accent hover:underline"
              onClick={() => {
                onOpenChange(false);
              }}
            >
              All keyboard shortcuts
            </Link>
          </Dialog.Description>
          <div className="grid gap-5 sm:grid-cols-2">
            <section
              aria-labelledby="shortcuts-always"
              className="grid content-start gap-2"
            >
              <h3 id="shortcuts-always" className="text-sm font-semibold">
                Everywhere
              </h3>
              <dl className="grid gap-1.5 text-sm">
                <div className="flex items-center justify-between gap-3">
                  <dt>Open the command palette</dt>
                  <dd>
                    <Keys keys="Ctrl+K" />
                  </dd>
                </div>
                <div className="flex items-center justify-between gap-3">
                  <dt>Close a dialog or menu</dt>
                  <dd>
                    <Keys keys="Esc" />
                  </dd>
                </div>
              </dl>
            </section>
            {groups.map(({ group, shortcuts: items }) => (
              <section
                key={group}
                aria-label={group}
                className="grid content-start gap-2"
              >
                <h3 className="text-sm font-semibold">{group}</h3>
                <dl className="grid gap-1.5 text-sm">
                  {alternatives(items).map(([description, keys]) => (
                    <div
                      key={description}
                      className="flex items-center justify-between gap-3"
                    >
                      <dt>{description}</dt>
                      <dd className="flex items-center gap-1">
                        {keys.map((key, index) => (
                          <span key={key} className="flex items-center gap-1">
                            {index > 0 && (
                              <span className="text-xs text-muted">or</span>
                            )}
                            <Keys keys={key} />
                          </span>
                        ))}
                      </dd>
                    </div>
                  ))}
                </dl>
              </section>
            ))}
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
