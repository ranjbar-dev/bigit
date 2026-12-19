"use client";
import { useContext, useEffect, useId, useRef, useState } from "react";
import Image from "next/image";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { AvatarError, checkAvatarFile } from "@/features/profile/avatar-image";
import { prepareAvatar } from "@/features/profile/avatar-upload";
import {
  EntityAvatar,
  bumpAvatarRevision,
  type AvatarEntity,
} from "@/features/shared/avatar";
import {
  Alert,
  ReadOnlySession,
  describeFailure,
} from "@/features/shared/form";
import type { Models } from "@/lib/api/client";

type Pending = {
  kind: "png" | "gif";
  base64: string;
  url: string;
  width: number;
  height: number;
};

/**
 * "Project avatar" / "Group avatar" (GitLab: Settings > General): choose an
 * image, see it at its final size, then save or cancel; remove the current
 * one. Still images become a square PNG in the browser; the server decodes
 * and re-encodes whatever it receives.
 */
export function AvatarSetting({
  kind,
  entity,
  onSave,
  onRemove,
}: {
  kind: "project" | "group";
  entity: AvatarEntity;
  /** Uploads the image and updates the caches. */
  onSave: (body: Models["SetAvatar"]) => Promise<void>;
  /** Removes the avatar and updates the caches. */
  onRemove: () => Promise<void>;
}) {
  const readOnly = useContext(ReadOnlySession);
  const input = useRef<HTMLInputElement>(null);
  const hintId = useId();
  const inputId = useId();
  const [pending, setPending] = useState<Pending>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const noun = kind === "project" ? "Project" : "Group";
  useEffect(
    () => () => {
      if (pending) URL.revokeObjectURL(pending.url);
    },
    [pending],
  );
  function reset() {
    setPending(undefined);
    if (input.current) input.current.value = "";
  }
  async function choose(file: File | undefined) {
    setError("");
    setPending(undefined);
    if (!file) return;
    const problem = checkAvatarFile(file);
    if (problem) {
      setError(problem);
      if (input.current) input.current.value = "";
      return;
    }
    setBusy(true);
    try {
      const prepared = await prepareAvatar(file);
      setPending({
        kind: prepared.kind,
        base64: prepared.base64,
        url: URL.createObjectURL(prepared.blob),
        width: prepared.kind === "gif" ? prepared.width : prepared.size,
        height: prepared.kind === "gif" ? prepared.height : prepared.size,
      });
    } catch (failure) {
      setError(
        failure instanceof AvatarError
          ? failure.message
          : "This file could not be read as an image.",
      );
      if (input.current) input.current.value = "";
    } finally {
      setBusy(false);
    }
  }
  async function run(change: () => Promise<void>, message: string) {
    setBusy(true);
    setError("");
    try {
      await change();
      bumpAvatarRevision();
      reset();
      toast.success(message);
    } catch (failure) {
      setError(describeFailure(failure));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="grid max-w-2xl gap-4">
      <div className="flex flex-wrap items-center gap-5">
        {pending ? (
          <Image
            src={pending.url}
            alt={"New " + kind + " avatar preview"}
            width={96}
            height={96}
            unoptimized
            className="size-24 rounded-2xl border border-line object-cover"
          />
        ) : (
          <EntityAvatar entity={entity} kind={kind} size={96} />
        )}
        <div className="grid min-w-0 flex-1 gap-1.5">
          <label htmlFor={inputId} className="text-sm font-medium">
            {noun} avatar
          </label>
          <input
            ref={input}
            id={inputId}
            type="file"
            accept="image/png,image/jpeg,image/webp,image/gif"
            aria-describedby={hintId}
            aria-invalid={error ? true : undefined}
            disabled={busy || readOnly}
            onChange={(e) => {
              void choose(e.currentTarget.files?.[0]);
            }}
            className="w-full max-w-md cursor-pointer rounded-lg border border-zinc-300 bg-panel text-sm text-muted file:mr-3 file:h-10 file:cursor-pointer file:border-0 file:border-r file:border-line file:bg-zinc-100 file:px-4 file:font-medium file:text-zinc-950 disabled:cursor-not-allowed disabled:opacity-60 dark:border-zinc-600 dark:file:bg-zinc-800 dark:file:text-zinc-50"
          />
          <p id={hintId} className="text-xs text-muted">
            PNG, JPEG, WebP or GIF. The image is cropped to a square and resized
            to at most 512 × 512 pixels (512 KB). Animated GIFs stay animated:
            at most 2 MB, 120 frames and 60 seconds.
          </p>
        </div>
      </div>
      {busy && !pending && (
        <p role="status" className="text-sm text-muted">
          Processing image…
        </p>
      )}
      {error && <Alert>{error}</Alert>}
      {(pending || entity.avatar_path) && (
        <div className="flex flex-wrap gap-2">
          {pending ? (
            <>
              <Button
                disabled={readOnly}
                pending={busy}
                onClick={() => {
                  void run(
                    () =>
                      onSave(
                        pending.kind === "gif"
                          ? { avatar_gif: pending.base64 }
                          : { avatar_png: pending.base64 },
                      ),
                    noun + " avatar updated",
                  );
                }}
              >
                Save avatar
              </Button>
              <Button variant="outline" disabled={busy} onClick={reset}>
                Cancel
              </Button>
            </>
          ) : (
            <Button
              variant="outline"
              disabled={busy || readOnly}
              onClick={() => {
                void run(onRemove, noun + " avatar removed");
              }}
            >
              Remove avatar
            </Button>
          )}
        </div>
      )}
      {pending && (
        <p className="text-xs text-muted" aria-live="polite">
          {pending.kind === "gif" ? "Animated preview" : "Preview"} at{" "}
          {pending.width} × {pending.height} pixels. Save to use it.
        </p>
      )}
    </div>
  );
}
