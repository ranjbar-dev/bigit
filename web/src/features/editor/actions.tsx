"use client";
import { useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import * as Dialog from "@radix-ui/react-dialog";
import { useQueryClient } from "@tanstack/react-query";
import {
  FilePlus2,
  FolderPlus,
  HardDrive,
  Pencil,
  Plus,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { decode } from "@/features/repository/file";
import { link, type Browse } from "@/features/repository/model";
import { Skeleton } from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { api, failure, type Models } from "@/lib/api/client";
import {
  CommitForm,
  mergeRequestLink,
  useIsBranch,
  useLastCommit,
} from "./commit";
import { useEditShortcut } from "@/features/shortcuts/pages";
import { isLfsPointer, lfsPointer } from "./model";

const canEdit = (project: Models["Project"]) =>
  project.access_level >= 30 && !project.archived;

/** "Edit" and "Delete" on a file (GitLab's blob header buttons). */
export function BlobActions({
  browse,
  file,
}: {
  browse: Browse;
  file: Models["RepositoryFile"];
}) {
  const { project, revision, path } = browse;
  const text = file.content != null ? decode(file.content) : null;
  const editable = text !== null && !isLfsPointer(text);
  useEditShortcut("Edit this file", "Repository", canEdit(project) && editable);
  if (!canEdit(project)) return null;
  return (
    <>
      {editable && (
        <Button variant="outline" className="h-8" asChild>
          <Link
            href={link(project, "edit", revision, path)}
            data-shortcut="edit"
          >
            <Pencil />
            Edit
          </Link>
        </Button>
      )}
      <DeleteFile browse={browse} />
    </>
  );
}

function DeleteFile({ browse }: { browse: Browse }) {
  const { path } = browse;
  const [open, setOpen] = useState(false);
  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <Dialog.Trigger asChild>
        <Button
          variant="outline"
          className="h-8 text-red-700 dark:text-red-300"
        >
          <Trash2 />
          Delete
        </Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[90dvh] w-[min(94vw,34rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-auto rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-center justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold wrap-anywhere">
              Delete {path.split("/").at(-1)}
            </Dialog.Title>
            <Dialog.Close aria-label="Close" className="text-muted">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-muted">
            The file is removed in a new commit. Its history stays in the
            repository.
          </Dialog.Description>
          {open && (
            <DeleteForm
              browse={browse}
              onDone={() => {
                setOpen(false);
              }}
            />
          )}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function DeleteForm({
  browse,
  onDone,
}: {
  browse: Browse;
  onDone: () => void;
}) {
  const { project, revision, path } = browse;
  const router = useRouter();
  const client = useQueryClient();
  const branch = useIsBranch(project, revision);
  const last = useLastCommit(project, revision, path);
  if (branch.isPending || last.isPending) return <Skeleton />;
  const directory = path.split("/").slice(0, -1).join("/");
  return (
    <CommitForm
      current={revision}
      isBranch={branch.data ?? false}
      submit="Delete file"
      defaultMessage={"Delete " + (path.split("/").at(-1) ?? path)}
      onCommit={async (target) => {
        const { response, error } = await api.DELETE(
          "/api/v1/projects/{id}/repository/files/{path}",
          {
            params: { path: { id: String(project.id), path } },
            body: {
              branch: target.branch,
              start_branch: target.start_branch,
              commit_message: target.commit_message,
              last_commit_id: last.data ?? undefined,
            },
          },
        );
        if (!response.ok) throw failure(response, error);
        await client.invalidateQueries({
          predicate: ({ queryKey }) =>
            ["tree", "file", "refs", "commits"].includes(String(queryKey[0])) &&
            queryKey[1] === project.id,
        });
        onDone();
        toast.success("The file was deleted.");
        router.push(
          target.mergeRequest && target.start_branch
            ? mergeRequestLink(project, target.branch, revision)
            : link(project, "tree", target.branch, directory || undefined),
        );
      }}
    />
  );
}

/** The "+" menu of a directory: new file, upload file, new directory. */
export function AddMenu({ browse }: { browse: Browse }) {
  const { project, revision, path } = browse;
  if (!canEdit(project)) return null;
  const items = [
    { view: "new", label: "New file", icon: FilePlus2 },
    { view: "upload", label: "Upload file", icon: Upload },
    { view: "create_dir", label: "New directory", icon: FolderPlus },
  ];
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="outline"
          size="icon"
          aria-label="Add to this directory"
        >
          <Plus />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuLabel className="text-xs text-muted">
          This directory
        </DropdownMenuLabel>
        {items.map(({ view, label, icon: Icon }) => (
          <DropdownMenuItem key={view} asChild>
            <Link href={link(project, view, revision, path || undefined)}>
              <Icon />
              {label}
            </Link>
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** The notice on a blob that is a Git LFS pointer: the object is stored with LFS. */
export function LfsNotice({ text }: { text: string }) {
  const format = useFormat();
  const pointer = lfsPointer(text);
  if (!isLfsPointer(text)) return null;
  return (
    <p className="flex flex-wrap items-center gap-2 border-b border-line p-3 text-sm">
      <span className="inline-flex items-center gap-1.5 rounded-full bg-indigo-50 px-2.5 py-0.5 text-xs font-semibold text-accent dark:bg-indigo-400/10">
        <HardDrive size={13} aria-hidden />
        Stored with Git LFS
      </span>
      <span className="text-muted">
        {pointer
          ? "The repository holds this pointer; the " +
            format.number(pointer.size) +
            "-byte object is fetched by the Git LFS client."
          : "The repository holds this pointer; the Git LFS client fetches the object."}
      </span>
    </p>
  );
}
