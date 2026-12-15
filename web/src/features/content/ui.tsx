"use client";
import { useId, useState, type ReactNode } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { Check, Copy, X } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Alert, describeFailure } from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { ApiFailure, type Models } from "@/lib/api/client";

type CloneSource = Pick<
  Models["Project"],
  "full_path" | "http_url_to_repo" | "ssh_url_to_repo"
>;

/**
 * The instance's clone URL prefixes, cut from a project's own clone URLs (the
 * API knows the external URL and the SSH host and port):
 * `https://host` and `git@host:` or `ssh://git@host:2222/`.
 */
export function cloneBases(project: CloneSource) {
  const tail = project.full_path + ".git";
  const cut = (url: string | null | undefined, suffix: string) =>
    url?.endsWith(suffix) ? url.slice(0, -suffix.length) : undefined;
  return {
    https: cut(project.http_url_to_repo, "/" + tail),
    ssh: cut(project.ssh_url_to_repo, tail),
  };
}

/**
 * Clone URLs of a repository path such as `group/p.wiki.git`, built from the
 * project's clone URLs. Without a project (personal snippets) HTTPS uses this
 * page's origin and there is no SSH URL to offer.
 */
export function cloneUrls(repositoryPath: string, project?: CloneSource) {
  const path = repositoryPath.replace(/^\/+/, "");
  const bases: { https?: string; ssh?: string } = project
    ? cloneBases(project)
    : {};
  const origin = typeof window === "undefined" ? "" : window.location.origin;
  const urls: { HTTPS: string; SSH?: string } = {
    HTTPS: (bases.https ?? origin) + "/" + path,
  };
  if (bases.ssh) urls.SSH = bases.ssh + path;
  return urls;
}

/** A read-only value with a copy button (clone URLs, links). */
export function CopyField({ label, value }: { label: string; value: string }) {
  const [copied, setCopied] = useState(false);
  const id = useId();
  return (
    <div className="grid min-w-0 gap-1.5">
      <label htmlFor={id} className="text-sm font-medium">
        {label}
      </label>
      <span className="flex min-w-0 gap-2">
        <Input
          id={id}
          readOnly
          value={value}
          className="font-mono"
          onFocus={(event) => {
            event.target.select();
          }}
        />
        <Button
          type="button"
          variant="outline"
          size="icon"
          className="shrink-0"
          aria-label={"Copy " + label}
          onClick={() => {
            void navigator.clipboard.writeText(value).then(
              () => {
                setCopied(true);
                toast.success(label + " copied.");
                setTimeout(() => {
                  setCopied(false);
                }, 2000);
              },
              () => {
                toast.error("Select the text and copy it manually.");
              },
            );
          }}
        >
          {copied ? <Check /> : <Copy />}
        </Button>
      </span>
    </div>
  );
}

/** Clone with HTTPS / SSH fields for a repository path such as `group/p.wiki.git`. */
export function CloneFields({
  path,
  project,
}: {
  path: string;
  project?: CloneSource;
}) {
  return (
    <div className="grid gap-3">
      {Object.entries(cloneUrls(path, project)).map(([method, url]) => (
        <CopyField key={method} label={"Clone with " + method} value={url} />
      ))}
    </div>
  );
}

/** The toast for a failed change: 409 and 429 get specific messages. */
export function failureToast(error: unknown, conflict?: string) {
  if (error instanceof ApiFailure && error.status === 409)
    toast.error(
      conflict ??
        error.detail ??
        "Someone else changed this in the meantime. Reload and try again.",
    );
  else toast.error(describeFailure(error));
}

/** A failure message for inline alerts, with the server's detail when it has one. */
export function failureText(error: unknown) {
  if (
    error instanceof ApiFailure &&
    error.detail &&
    [400, 403, 409, 413, 422].includes(error.status)
  )
    return error.detail;
  return describeFailure(error);
}

/**
 * A confirmation dialog: `onConfirm` runs on the confirm button; its error
 * stays in the dialog, success closes it.
 */
export function Confirm({
  trigger,
  title,
  description,
  confirm,
  onConfirm,
  children,
}: {
  trigger: ReactNode;
  title: string;
  description: ReactNode;
  confirm: string;
  onConfirm: () => Promise<unknown>;
  children?: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const hydrated = useHydrated();
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        if (busy) return;
        setOpen(next);
        setError("");
      }}
    >
      <Dialog.Trigger asChild>{trigger}</Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[90dvh] w-[min(94vw,28rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-auto rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold">
              {title}
            </Dialog.Title>
            <Dialog.Close aria-label="Close" className="text-muted">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-muted">
            {description}
          </Dialog.Description>
          {children}
          {error && <Alert>{error}</Alert>}
          <div className="flex flex-wrap justify-end gap-2">
            <Dialog.Close asChild>
              <Button variant="outline" disabled={busy}>
                Cancel
              </Button>
            </Dialog.Close>
            <Button
              className="bg-red-600 hover:bg-red-700"
              disabled={busy || !hydrated}
              onClick={() => {
                setBusy(true);
                setError("");
                onConfirm()
                  .then(() => {
                    setOpen(false);
                  })
                  .catch((failure: unknown) => {
                    setError(failureText(failure));
                  })
                  .finally(() => {
                    setBusy(false);
                  });
              }}
            >
              {busy ? "Please wait…" : confirm}
            </Button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** An empty state panel body. */
export function Empty({
  icon,
  title,
  children,
  heading = "h2",
}: {
  icon: ReactNode;
  title: string;
  children?: ReactNode;
  /** `h1` when the empty state is the whole page (no page title above it). */
  heading?: "h1" | "h2";
}) {
  const Heading = heading;
  return (
    <div className="grid justify-items-center gap-3 rounded-xl border border-line bg-panel px-5 py-14 text-center shadow-xs sm:py-16">
      {icon}
      <Heading className="text-lg font-semibold">{title}</Heading>
      {children}
    </div>
  );
}
