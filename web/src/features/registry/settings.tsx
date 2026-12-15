"use client";
import { NotFound } from "@/features/issues/components";
import { useState } from "react";
import Link from "next/link";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import {
  Alert,
  describeFailure,
  Retry,
  Section,
  Skeleton,
} from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { useFormat } from "@/features/shared/format";
import { Breadcrumbs, TimeAgo } from "@/features/issues/components";
import type { Group, Project } from "@/features/issues/model";
import { SettingsBlock } from "@/features/shared/settings";
import { formatBytes } from "@/features/ci/model";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import { registryKeys } from "./api";
import {
  CADENCES,
  cleanupDraft,
  cleanupSchema,
  KEEP_N,
  OLDER_THAN,
  registryLink,
  type CleanupDraft,
} from "./model";
import { SigningKeys } from "./keys";
import { toastFailure } from "./ui";

const checkbox = "mt-1 size-4 accent-indigo-600";

function Toggle({
  checked,
  onChange,
  label,
  hint,
  disabled,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
  hint: string;
  disabled?: boolean;
}) {
  return (
    <label className="flex items-start gap-2">
      <input
        type="checkbox"
        className={checkbox}
        checked={checked}
        disabled={disabled}
        onChange={(event) => {
          onChange(event.target.checked);
        }}
      />
      <span>
        {label}
        <span className="block text-xs text-muted">{hint}</span>
      </span>
    </label>
  );
}

/** Bytes used against a quota, as text and a meter (0 = unlimited). */
export function Usage({
  used,
  quota,
  label,
}: {
  used: number;
  quota: number;
  label: string;
}) {
  const share = quota > 0 ? Math.min(1, used / quota) : 0;
  return (
    <div className="grid gap-1.5">
      <p className="text-sm">
        <span className="font-medium">{label}:</span> {formatBytes(used)}
        {quota > 0
          ? " of " +
            formatBytes(quota) +
            " (" +
            String(Math.round(share * 100)) +
            "%)"
          : " (no quota)"}
      </p>
      {quota > 0 && (
        <meter
          aria-label={label}
          className="h-2 w-full max-w-md"
          min={0}
          max={quota}
          low={quota * 0.75}
          high={quota * 0.9}
          optimum={0}
          value={used}
        />
      )}
    </div>
  );
}

function ContainerRegistrySettings({ project }: { project: Project }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const settings = useQuery({
    queryKey: registryKeys.settings(project.id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/registry/settings", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  const [draft, setDraft] = useState<Models["RegistrySettingsInput"]>();
  const save = useMutation({
    mutationFn: (body: Models["RegistrySettingsInput"]) =>
      read(
        api.PUT("/api/v1/projects/{id}/registry/settings", {
          params: { path: { id: String(project.id) } },
          body,
        }),
      ),
    onSuccess: (saved) => {
      client.setQueryData(registryKeys.settings(project.id), saved);
      void client.invalidateQueries({
        queryKey: registryKeys.repositories(project.id),
      });
      setDraft(undefined);
      toast.success("Container registry settings saved.");
    },
    onError: (error) => {
      toastFailure(
        error,
        "This project is archived; its settings can’t be changed.",
      );
    },
  });
  if (settings.isPending) return <Skeleton />;
  if (settings.isError)
    return <Retry error={settings.error} refetch={settings.refetch} />;
  const value = {
    registry_enabled: draft?.registry_enabled ?? settings.data.registry_enabled,
    require_signed_images:
      draft?.require_signed_images ?? settings.data.require_signed_images,
  };
  return (
    <form
      method="post"
      className="grid max-w-2xl gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        save.mutate(value);
      }}
    >
      <Toggle
        label="Container registry"
        hint="Every project can have its own space to store its Docker images."
        checked={value.registry_enabled}
        onChange={(checked) => {
          setDraft({ ...value, registry_enabled: checked });
        }}
      />
      <Toggle
        label="Require signed images"
        hint="Pulls of images without a signature verified by a trusted key of this project, its groups or the instance are denied."
        checked={value.require_signed_images}
        onChange={(checked) => {
          setDraft({ ...value, require_signed_images: checked });
        }}
      />
      <Usage label="Storage used" used={settings.data.storage_size} quota={0} />
      <p className="text-xs text-muted">
        Images are pushed to{" "}
        <code className="font-mono">{settings.data.image_prefix}</code>.{" "}
        <Link
          href={registryLink(project)}
          className="text-accent underline underline-offset-2"
        >
          View the container registry
        </Link>
      </p>
      <div>
        <Button type="submit" disabled={!hydrated || save.isPending || !draft}>
          {save.isPending ? "Saving…" : "Save changes"}
        </Button>
      </div>
    </form>
  );
}

function CleanupPolicyForm({ project }: { project: Project }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const format = useFormat();
  const policy = useQuery({
    queryKey: registryKeys.cleanup(project.id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/registry/cleanup_policy", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  if (policy.isPending) return <Skeleton />;
  if (policy.isError)
    return <Retry error={policy.error} refetch={policy.refetch} />;
  return (
    <CleanupEditor
      key={policy.dataUpdatedAt}
      project={project}
      policy={policy.data}
      hydrated={hydrated}
      onSaved={(saved) => {
        client.setQueryData(registryKeys.cleanup(project.id), saved);
      }}
      format={format}
    />
  );
}

/** The cleanup policy form with its dry-run preview. */
export function CleanupEditor({
  project,
  policy,
  hydrated,
  onSaved,
  format,
}: {
  project: Project;
  policy: Models["CleanupPolicy"];
  hydrated: boolean;
  onSaved: (saved: Models["CleanupPolicy"]) => void;
  format: ReturnType<typeof useFormat>;
}) {
  const [draft, setDraft] = useState<CleanupDraft>(() => cleanupDraft(policy));
  const [errors, setErrors] = useState<
    Partial<Record<keyof CleanupDraft, string>>
  >({});
  const [failure, setFailure] = useState("");
  const [preview, setPreview] = useState<Models["CleanupPreview"]>();
  const set = <K extends keyof CleanupDraft>(
    key: K,
    value: CleanupDraft[K],
  ) => {
    setDraft((current) => ({ ...current, [key]: value }));
    setPreview(undefined);
  };
  function parse() {
    const parsed = cleanupSchema.safeParse(draft);
    if (!parsed.success) {
      const next: Partial<Record<keyof CleanupDraft, string>> = {};
      for (const issue of parsed.error.issues)
        next[issue.path[0] as keyof CleanupDraft] ??= issue.message;
      setErrors(next);
      return undefined;
    }
    setErrors({});
    return parsed.data;
  }
  const failed = (error: unknown) => {
    setFailure(
      error instanceof ApiFailure && error.status === 400
        ? (error.detail ?? "Check the patterns and options.")
        : describeFailure(error),
    );
  };
  const save = useMutation({
    mutationFn: (body: Models["CleanupPolicyInput"]) =>
      read(
        api.PUT("/api/v1/projects/{id}/registry/cleanup_policy", {
          params: { path: { id: String(project.id) } },
          body,
        }),
      ),
    onSuccess: (saved) => {
      toast.success("Cleanup policy saved.");
      onSaved(saved);
    },
    onError: failed,
  });
  const dryRun = useMutation({
    mutationFn: (body: Models["CleanupPolicyInput"]) =>
      read(
        api.POST("/api/v1/projects/{id}/registry/cleanup_policy/dry_run", {
          params: { path: { id: String(project.id) } },
          body,
        }),
      ),
    onSuccess: setPreview,
    onError: failed,
  });
  const hint = (key: keyof CleanupDraft, text: string) => (
    <span
      id={"cleanup-" + key + "-hint"}
      className={
        errors[key]
          ? "text-xs text-red-700 dark:text-red-400"
          : "text-xs text-muted"
      }
    >
      {errors[key] ?? text}
    </span>
  );
  return (
    <form
      method="post"
      noValidate
      aria-label="Cleanup policy"
      className="grid max-w-2xl gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        setFailure("");
        const body = parse();
        if (body) save.mutate(body);
      }}
    >
      <Toggle
        label="Enabled"
        hint="Run the policy on its schedule. The newest tag and “latest” are never removed."
        checked={draft.enabled}
        onChange={(checked) => {
          set("enabled", checked);
        }}
      />
      <label className="grid gap-1.5">
        <span className="font-medium">Run cleanup</span>
        <Select
          value={draft.cadence}
          onChange={(event) => {
            set("cadence", event.target.value);
          }}
        >
          {CADENCES.map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </Select>
      </label>
      <fieldset className="grid gap-4 rounded-lg border border-line p-4">
        <legend className="px-1 font-semibold">Keep these tags</legend>
        <label className="grid gap-1.5">
          <span className="font-medium">Keep the most recent</span>
          <Select
            value={draft.keep_n}
            aria-invalid={!!errors.keep_n}
            onChange={(event) => {
              set("keep_n", event.target.value);
            }}
          >
            <option value="">No limit</option>
            {KEEP_N.map((n) => (
              <option key={n} value={String(n)}>
                {n === 1
                  ? "1 tag per image name"
                  : String(n) + " tags per image name"}
              </option>
            ))}
          </Select>
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Keep tags matching</span>
          <Input
            value={draft.name_regex_keep}
            className="font-mono"
            spellCheck={false}
            autoComplete="off"
            maxLength={255}
            placeholder="v.+|main|release-.*"
            aria-invalid={!!errors.name_regex_keep}
            aria-describedby="cleanup-name_regex_keep-hint"
            onChange={(event) => {
              set("name_regex_keep", event.target.value);
            }}
          />
          {hint(
            "name_regex_keep",
            "Tags whose whole name matches this RE2 pattern are always kept.",
          )}
        </label>
      </fieldset>
      <fieldset className="grid gap-4 rounded-lg border border-line p-4">
        <legend className="px-1 font-semibold">Remove these tags</legend>
        <label className="grid gap-1.5">
          <span className="font-medium">Remove tags older than</span>
          <Select
            value={draft.older_than}
            aria-invalid={!!errors.older_than}
            onChange={(event) => {
              set("older_than", event.target.value);
            }}
          >
            <option value="">Any age</option>
            {OLDER_THAN.map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </Select>
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Remove tags matching</span>
          <Input
            value={draft.name_regex}
            className="font-mono"
            spellCheck={false}
            autoComplete="off"
            maxLength={255}
            placeholder=".*"
            aria-invalid={!!errors.name_regex}
            aria-describedby="cleanup-name_regex-hint"
            onChange={(event) => {
              set("name_regex", event.target.value);
            }}
          />
          {hint(
            "name_regex",
            "Tags whose whole name matches are removed. Leave empty to remove nothing.",
          )}
        </label>
      </fieldset>
      {(policy.last_run_at || policy.next_run_at) && (
        <p className="text-xs text-muted">
          {policy.last_run_at && (
            <>
              Last run <TimeAgo value={policy.last_run_at} />
              {policy.last_run_deleted !== null &&
              policy.last_run_deleted !== undefined
                ? " (" +
                  format.number(policy.last_run_deleted) +
                  " tags removed)"
                : ""}
              .{" "}
            </>
          )}
          {policy.next_run_at && draft.enabled && (
            <>Next run {format.dateTime(policy.next_run_at)}.</>
          )}
        </p>
      )}
      {failure && <Alert>{failure}</Alert>}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={!hydrated || save.isPending}>
          {save.isPending ? "Saving…" : "Save cleanup policy"}
        </Button>
        <Button
          type="button"
          variant="outline"
          disabled={!hydrated || dryRun.isPending}
          onClick={() => {
            setFailure("");
            const body = parse();
            if (body) dryRun.mutate(body);
          }}
        >
          {dryRun.isPending ? "Checking…" : "Preview (dry run)"}
        </Button>
      </div>
      {preview && <CleanupPreview preview={preview} />}
    </form>
  );
}

export function CleanupPreview({
  preview,
}: {
  preview: Models["CleanupPreview"];
}) {
  return (
    <section
      aria-label="Dry run result"
      className="grid gap-2 rounded-lg border border-line p-4"
    >
      <h3 className="font-semibold" role="status">
        {preview.total === 0
          ? "No tags would be removed now."
          : String(preview.total) +
            (preview.total === 1 ? " tag would" : " tags would") +
            " be removed now."}
      </h3>
      {preview.tags.length > 0 && (
        <ul className="grid max-h-72 gap-1 overflow-y-auto font-mono text-xs">
          {preview.tags.map((tag) => (
            <li
              key={String(tag.repository_id) + ":" + tag.name}
              className="flex flex-wrap gap-x-3"
            >
              <span className="wrap-anywhere">
                {tag.repository_path + ":" + tag.name}
              </span>
              <span className="font-sans text-muted">
                created <TimeAgo value={tag.created_at} />
              </span>
            </li>
          ))}
        </ul>
      )}
      {preview.total > preview.tags.length && (
        <p className="text-xs text-muted">
          Showing the first {preview.tags.length} of {preview.total}.
        </p>
      )}
    </section>
  );
}

function PackageSettings({ project }: { project: Project }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const format = useFormat();
  const key = ["packages", project.id, "settings"];
  const settings = useQuery({
    queryKey: key,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/packages/settings", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  const [enabled, setEnabled] = useState<boolean>();
  const save = useMutation({
    mutationFn: (packages_enabled: boolean) =>
      read(
        api.PUT("/api/v1/projects/{id}/packages/settings", {
          params: { path: { id: String(project.id) } },
          body: { packages_enabled },
        }),
      ),
    onSuccess: (saved) => {
      client.setQueryData(key, saved);
      void client.invalidateQueries({ queryKey: ["packages", project.id] });
      setEnabled(undefined);
      toast.success("Package registry settings saved.");
    },
    onError: (error) => {
      toastFailure(
        error,
        "This project is archived; its settings can’t be changed.",
      );
    },
  });
  if (settings.isPending) return <Skeleton />;
  if (settings.isError)
    return <Retry error={settings.error} refetch={settings.refetch} />;
  const value = enabled ?? settings.data.packages_enabled;
  return (
    <form
      method="post"
      className="grid max-w-2xl gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        save.mutate(value);
      }}
    >
      <Toggle
        label="Package registry"
        hint="Publish npm, Cargo and generic packages to this project. When off, package pages and clients get “not found”."
        checked={value}
        onChange={setEnabled}
      />
      <Usage
        label="Package storage"
        used={settings.data.used_bytes}
        quota={settings.data.quota_bytes}
      />
      <p className="text-xs text-muted">
        {format.number(settings.data.files_count)} files stored.
      </p>
      <div>
        <Button
          type="submit"
          disabled={!hydrated || save.isPending || enabled === undefined}
        >
          {save.isPending ? "Saving…" : "Save changes"}
        </Button>
      </div>
    </form>
  );
}

/** Settings > Packages and registries of a project (Maintainer+). */
export function ProjectRegistrySettings({ project }: { project: Project }) {
  if (project.access_level < 40) return <NotFound what="page" />;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[{ label: "Packages and registries settings" }]}
      />
      <Section
        title="Packages and registries"
        description="Container registry, cleanup policies, signing keys and the package registry."
      >
        <div className="grid grid-cols-[minmax(0,1fr)] gap-6">
          <SettingsBlock
            id="container-registry"
            title="Container registry"
            description="Turn the registry on or off and require signed images."
            open
          >
            <ContainerRegistrySettings project={project} />
          </SettingsBlock>
          <SettingsBlock
            id="cleanup-policy"
            title="Cleanup policies"
            description="Remove tags you no longer need on a schedule. Preview what a policy would remove before saving it."
          >
            <CleanupPolicyForm project={project} />
          </SettingsBlock>
          <SettingsBlock
            id="signing-keys"
            title="Signing keys"
            description="Public keys whose cosign signatures are trusted for this project’s images."
          >
            <SigningKeys scope={{ kind: "project", id: project.id }} />
          </SettingsBlock>
          <SettingsBlock
            id="package-registry"
            title="Package registry"
            description="Turn the package registry on or off and see its storage."
          >
            <PackageSettings project={project} />
          </SettingsBlock>
        </div>
      </Section>
    </div>
  );
}

/** Group Settings > Packages and registries: the group's signing keys (Maintainer+). */
export function GroupRegistrySettings({ group }: { group: Group }) {
  if (group.access_level < 40) return <NotFound what="page" />;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={group.full_path}
        trail={[{ label: "Packages and registries settings" }]}
      />
      <Section title="Packages and registries">
        <SettingsBlock
          id="signing-keys"
          title="Signing keys"
          description="Public keys trusted for images of every project in this group and its subgroups."
          open
        >
          <SigningKeys scope={{ kind: "group", id: group.id }} />
        </SettingsBlock>
      </Section>
    </div>
  );
}
