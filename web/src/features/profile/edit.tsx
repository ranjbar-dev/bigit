"use client";
import { useContext, useEffect, useId, useRef, useState } from "react";
import Image from "next/image";
import Link from "next/link";
import { z } from "zod";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import {
  Alert,
  Field,
  Form,
  Panel,
  ReadOnlySession,
  Section,
  describeFailure,
} from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { api, read, type Models } from "@/lib/api/client";
import { UserAvatar, bumpAvatarRevision } from "./avatar";
import { AvatarError, checkAvatarFile } from "./avatar-image";
import { prepareAvatar } from "./avatar-upload";

export const profileSchema = z.object({
  name: z
    .string()
    .trim()
    .min(1, "Enter your full name.")
    .max(128, "Use 128 characters or fewer."),
});

const readOnlyInput = "bg-zinc-100 text-muted dark:bg-zinc-900";

export function EditProfile() {
  const account = useAccount();
  const user = account.data;
  if (!user) return <Loading variant="page" />;
  return (
    <Section
      title="Edit profile"
      description="This information appears on your profile and in activity across BiGit."
    >
      <AvatarSettings user={user} />
      <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <div className="grid content-start gap-1.5">
          <h2 className="text-base font-semibold">Main settings</h2>
          <p className="text-muted">
            Your name is shown next to your username.
          </p>
        </div>
        <ProfileForm user={user} />
      </Panel>
    </Section>
  );
}

function ProfileForm({ user }: { user: Models["User"] }) {
  const client = useQueryClient();
  return (
    <Form
      submit="Update profile settings"
      className="max-w-xl justify-items-start [&>*]:w-full [&>button]:w-auto"
      onSave={async (fields) => {
        const body = profileSchema.parse(fields);
        client.setQueryData(
          ["user"],
          await read(api.PATCH("/api/v1/user", { body })),
        );
        toast.success("Profile updated");
      }}
    >
      <Field label="Full name">
        <Input
          name="name"
          defaultValue={user.name}
          required
          maxLength={128}
          autoComplete="name"
        />
      </Field>
      <Field
        label="Username"
        hint="Your username is part of your profile and project URLs. It can’t be changed here."
      >
        <Input value={user.username} readOnly className={readOnlyInput} />
      </Field>
      <Field label="Email">
        <Input
          value={user.email}
          readOnly
          type="email"
          className={readOnlyInput}
        />
      </Field>
      <p className="text-xs text-muted">
        To use a different email address,{" "}
        <Link
          href="/-/profile/account"
          className="text-accent underline underline-offset-2"
        >
          change it in Account settings
        </Link>
        .
      </p>
    </Form>
  );
}

type Pending = {
  kind: "png" | "gif";
  base64: string;
  url: string;
  width: number;
  height: number;
};

function AvatarSettings({ user }: { user: Models["User"] }) {
  const client = useQueryClient();
  const readOnly = useContext(ReadOnlySession);
  const input = useRef<HTMLInputElement>(null);
  const hintId = useId();
  const inputId = useId();
  const [pending, setPending] = useState<Pending>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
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
  async function save(body: Models["UpdateProfile"], message: string) {
    setBusy(true);
    setError("");
    try {
      client.setQueryData(
        ["user"],
        await read(api.PATCH("/api/v1/user", { body })),
      );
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
    <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
      <div className="grid content-start gap-1.5">
        <h2 className="text-base font-semibold">Public avatar</h2>
        <p className="text-muted">
          Upload a picture. It is cropped to a square and resized to at most 512
          × 512 pixels. Animated GIFs play, except for people who prefer reduced
          motion.
        </p>
      </div>
      <div className="grid min-w-0 gap-5">
        <div className="flex flex-wrap items-center gap-5">
          {pending ? (
            <Image
              src={pending.url}
              alt="New avatar preview"
              width={96}
              height={96}
              unoptimized
              className="size-24 rounded-full border border-line object-cover"
            />
          ) : (
            <UserAvatar user={user} size={96} />
          )}
          <div className="grid min-w-0 flex-1 gap-1.5">
            <label htmlFor={inputId} className="font-medium">
              {user.avatar_path ? "Replace avatar" : "Upload avatar"}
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
              PNG, JPEG, WebP or GIF. Still images are converted to PNG in your
              browser and must fit in 512 KB. Animated GIFs are kept animated:
              at most 2 MB, 512 × 512 pixels, 120 frames and 60 seconds.
            </p>
          </div>
        </div>
        {busy && !pending && (
          <p role="status" className="text-muted">
            Processing image…
          </p>
        )}
        {error && <Alert>{error}</Alert>}
        <div className="flex flex-wrap gap-2">
          {pending && (
            <>
              <Button
                disabled={readOnly}
                pending={busy}
                onClick={() => {
                  void save(
                    pending.kind === "gif"
                      ? { avatar_gif: pending.base64 }
                      : { avatar_png: pending.base64 },
                    "Avatar updated",
                  );
                }}
              >
                Save avatar
              </Button>
              <Button variant="outline" disabled={busy} onClick={reset}>
                Cancel
              </Button>
            </>
          )}
          {!pending && user.avatar_path && (
            <Button
              variant="outline"
              disabled={busy || readOnly}
              onClick={() => {
                void save({ remove_avatar: true }, "Avatar removed");
              }}
            >
              Remove avatar
            </Button>
          )}
        </div>
        {pending && (
          <p className="text-xs text-muted" aria-live="polite">
            {pending.kind === "gif" ? "Animated preview" : "Preview"} at{" "}
            {pending.width} × {pending.height} pixels. Save to use it.
          </p>
        )}
      </div>
    </Panel>
  );
}
