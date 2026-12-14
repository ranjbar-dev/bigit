"use client";
import { useEffect, useRef, useState, type ReactNode } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { useInfiniteQuery, type QueryKey } from "@tanstack/react-query";
import { Check, Copy, X } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Alert, describeFailure, Panel } from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { ApiFailure } from "@/lib/api/client";
import { cn } from "@/lib/utils";

/** Copies `text` and confirms with a check mark for two seconds. */
export function CopyButton({
  text,
  label,
  className,
}: {
  text: string;
  label: string;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);
  return (
    <Button
      type="button"
      variant="outline"
      size="icon"
      className={cn("size-8 shrink-0", className)}
      aria-label={copied ? "Copied" : label}
      title={label}
      onClick={() => {
        void navigator.clipboard.writeText(text).then(
          () => {
            setCopied(true);
            setTimeout(() => {
              setCopied(false);
            }, 2000);
          },
          () => {
            toast.error("Couldn’t copy to the clipboard.");
          },
        );
      }}
    >
      {copied ? <Check /> : <Copy />}
    </Button>
  );
}

/** A labelled block of commands or configuration with a copy button. */
export function CodeBlock({
  code,
  label,
  className,
}: {
  code: string;
  label: string;
  className?: string;
}) {
  return (
    <figure className={cn("grid min-w-0 gap-1.5", className)}>
      <figcaption className="text-xs font-semibold text-muted">
        {label}
      </figcaption>
      <div className="flex min-w-0 items-start gap-2 rounded-lg border border-line bg-zinc-50 p-2 dark:bg-zinc-900">
        <pre
          tabIndex={0}
          aria-label={label}
          className="min-w-0 flex-1 overflow-x-auto px-1 py-1 font-mono text-xs leading-relaxed whitespace-pre"
        >
          <code>{code}</code>
        </pre>
        <CopyButton text={code} label={"Copy " + label.toLowerCase()} />
      </div>
    </figure>
  );
}

/** Shows a 409 or 429 (and every other failure) as a toast. */
export function toastFailure(error: unknown, conflict?: string) {
  if (error instanceof ApiFailure && error.status === 409 && conflict)
    toast.error(conflict);
  else toast.error(describeFailure(error));
}

/**
 * A destructive confirmation (GitLab's "type the name to confirm" pattern
 * when `confirmText` is given). The action stays disabled until it matches.
 */
export function ConfirmDialog({
  open,
  onOpenChange,
  title,
  children,
  confirmText,
  action,
  onConfirm,
  conflict,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  children: ReactNode;
  confirmText?: string;
  action: string;
  onConfirm: () => Promise<unknown>;
  conflict?: string;
}) {
  const hydrated = useHydrated();
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const matches = confirmText === undefined || typed === confirmText;
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        if (busy) return;
        if (!next) {
          setTyped("");
          setError("");
        }
        onOpenChange(next);
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[92dvh] w-[min(94vw,32rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-y-auto rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold">
              {title}
            </Dialog.Title>
            <Dialog.Close aria-label="Close" disabled={busy}>
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description asChild>
            <div className="grid gap-2 text-sm wrap-anywhere">{children}</div>
          </Dialog.Description>
          <form
            method="post"
            className="grid gap-4"
            onSubmit={(event) => {
              event.preventDefault();
              if (!matches || busy) return;
              setBusy(true);
              setError("");
              onConfirm()
                .then(() => {
                  setTyped("");
                  onOpenChange(false);
                })
                .catch((failure: unknown) => {
                  setError(
                    failure instanceof ApiFailure &&
                      failure.status === 409 &&
                      conflict
                      ? conflict
                      : describeFailure(failure),
                  );
                })
                .finally(() => {
                  setBusy(false);
                });
            }}
          >
            {confirmText !== undefined && (
              <label className="grid gap-1.5">
                <span>
                  Type{" "}
                  <code className="font-mono font-semibold">{confirmText}</code>{" "}
                  to confirm:
                </span>
                <Input
                  value={typed}
                  autoComplete="off"
                  spellCheck={false}
                  className="font-mono"
                  onChange={(event) => {
                    setTyped(event.target.value);
                  }}
                />
              </label>
            )}
            {error && <Alert>{error}</Alert>}
            <div className="flex flex-wrap justify-end gap-2">
              <Dialog.Close asChild>
                <Button type="button" variant="outline" disabled={busy}>
                  Cancel
                </Button>
              </Dialog.Close>
              <Button
                type="submit"
                className="bg-red-600 hover:bg-red-700"
                disabled={!hydrated || !matches || busy}
              >
                {busy ? "Please wait…" : action}
              </Button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** A side sheet (a modal dialog anchored to the right edge). */
export function Drawer({
  open,
  onOpenChange,
  title,
  description,
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  children: ReactNode;
}) {
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed inset-y-0 right-0 z-50 grid w-[min(100vw,48rem)] grid-rows-[auto_minmax(0,1fr)] border-l border-line bg-panel shadow-xl">
          <div className="flex items-start justify-between gap-3 border-b border-line p-4 sm:p-5">
            <div className="grid min-w-0 gap-1">
              <Dialog.Title className="text-lg font-semibold wrap-anywhere">
                {title}
              </Dialog.Title>
              {description ? (
                <Dialog.Description className="text-sm text-muted wrap-anywhere">
                  {description}
                </Dialog.Description>
              ) : (
                <Dialog.Description className="sr-only">
                  {title}
                </Dialog.Description>
              )}
            </div>
            <Dialog.Close
              aria-label="Close"
              className="grid size-9 shrink-0 place-items-center rounded-lg hover:bg-zinc-100 dark:hover:bg-zinc-800"
            >
              <X size={18} />
            </Dialog.Close>
          </div>
          <div className="min-h-0 overflow-y-auto p-4 sm:p-5">{children}</div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** An empty list: an icon, a heading, a sentence and an optional action. */
export function EmptyState({
  icon,
  title,
  children,
  action,
}: {
  icon: ReactNode;
  title: string;
  children?: ReactNode;
  action?: ReactNode;
}) {
  return (
    <Panel className="grid justify-items-center gap-3 py-12 text-center">
      <span className="text-accent" aria-hidden>
        {icon}
      </span>
      <h2 className="text-lg font-semibold">{title}</h2>
      {children && <div className="max-w-md text-muted">{children}</div>}
      {action}
    </Panel>
  );
}

/** `X-Next-Cursor`, percent-decoded (the registry encodes tag names). */
export function nextCursor(response: Response) {
  const raw = response.headers.get("X-Next-Cursor");
  if (!raw) return undefined;
  try {
    return decodeURIComponent(raw);
  } catch {
    return undefined;
  }
}

/**
 * Keyset pages with an opaque string cursor (`X-Next-Cursor`), loaded with
 * "Load more" (`LoadMore` from shared/pages).
 */
export function useKeyset<T>(
  queryKey: QueryKey,
  request: (
    cursor: string | undefined,
  ) => Promise<{ response: Response; data?: T[]; error?: unknown }>,
  options: { enabled?: boolean; refetchInterval?: number | false } = {},
) {
  const pages = useInfiniteQuery({
    queryKey,
    enabled: options.enabled,
    refetchInterval: options.refetchInterval,
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) => {
      const { response, data } = await request(pageParam);
      if (!response.ok || !data) throw new ApiFailure(response.status);
      const next = nextCursor(response);
      return { data, next: next && next !== pageParam ? next : undefined };
    },
    getNextPageParam: (page) => page.next,
  });
  return {
    ...pages,
    items: pages.data?.pages.flatMap((page) => page.data) ?? [],
  };
}

/** A two-column definition list row. */
export function Fact({
  term,
  children,
}: {
  term: string;
  children: ReactNode;
}) {
  return (
    <div className="grid min-w-0 gap-0.5">
      <dt className="text-xs text-muted">{term}</dt>
      <dd className="min-w-0 wrap-anywhere">{children}</dd>
    </div>
  );
}

/**
 * Calls `tick` every `ms` while `active` and the tab is visible. Used where
 * the server has no event topic (registry scans, webhook deliveries).
 */
export function usePoll(active: boolean, tick: () => void, ms = 5000) {
  const latest = useRef(tick);
  useEffect(() => {
    latest.current = tick;
  });
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") latest.current();
    }, ms);
    return () => {
      clearInterval(timer);
    };
  }, [active, ms]);
}
