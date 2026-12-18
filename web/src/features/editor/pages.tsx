"use client";
import { useState } from "react";
import dynamic from "next/dynamic";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { FileWarning, Upload } from "lucide-react";
import { toast } from "sonner";
import { Input } from "@/components/ui/input";
import { Breadcrumbs, NotFound } from "@/features/issues/components";
import { isNotFound, type Project } from "@/features/issues/model";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { decode } from "@/features/repository/file";
import { link, validParts } from "@/features/repository/model";
import { Alert, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useFormat } from "@/features/shared/format";
import { api, read } from "@/lib/api/client";
import {
  CommitForm,
  mergeRequestLink,
  useIsBranch,
  useLastCommit,
  type CommitTarget,
} from "./commit";
import { EDIT_LIMIT, isLfsPointer, joinPath, pathProblem } from "./model";

const CodeEditor = dynamic(() => import("./code-editor"), {
  ssr: false,
  loading: () => <Loading label="Loading editor" className="h-full" />,
});

export const canEditRepository = (project: Project) =>
  project.access_level >= 30 && !project.archived;

/** `/-/edit|new|upload|create_dir/<ref>/<path>` (GitLab's web editor URLs). */
export function EditorPages({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  const [view, ref, ...parts] = route;
  const path = parts.join("/");
  const trail = [
    { label: "Repository", href: link(project, "tree", ref) },
    {
      label:
        view === "edit"
          ? "Edit " + (parts.at(-1) ?? "")
          : view === "upload"
            ? "Upload file"
            : view === "create_dir"
              ? "New directory"
              : "New file",
    },
  ];
  const body = !canEditRepository(project) ? (
    <Alert>
      You need at least the Developer role to change files in this repository.
    </Alert>
  ) : view === "edit" ? (
    <EditFile project={project} reference={ref} path={path} />
  ) : view === "upload" ? (
    <UploadFile project={project} reference={ref} directory={path} />
  ) : view === "create_dir" ? (
    <NewDirectory project={project} reference={ref} directory={path} />
  ) : (
    <NewFile project={project} reference={ref} directory={path} />
  );
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={project.full_path} trail={trail} />
      {body}
    </div>
  );
}

/** After a commit: the merge request form for a new branch, else the file. */
function useFinish(project: Project, reference: string) {
  const router = useRouter();
  const client = useQueryClient();
  return async (target: CommitTarget, href: (branch: string) => string) => {
    await client.invalidateQueries({
      predicate: ({ queryKey }) =>
        (queryKey[0] === "tree" ||
          queryKey[0] === "file" ||
          queryKey[0] === "refs" ||
          queryKey[0] === "commits") &&
        queryKey[1] === project.id,
    });
    toast.success(
      target.start_branch
        ? "Your changes were committed to the new branch " + target.branch + "."
        : "Your changes were committed.",
    );
    router.push(
      target.mergeRequest && target.start_branch
        ? mergeRequestLink(project, target.branch, reference)
        : href(target.branch),
    );
  };
}

function Heading({ children }: { children: string }) {
  return (
    <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere">
      {children}
    </h1>
  );
}

function EditFile({
  project,
  reference,
  path,
}: {
  project: Project;
  reference: string;
  path: string;
}) {
  const format = useFormat();
  const finish = useFinish(project, reference);
  const file = useQuery({
    queryKey: ["file", project.id, reference, path],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/files/{path}", {
          params: {
            path: { id: String(project.id), path },
            query: { ref: reference },
          },
        }),
      ),
  });
  const branch = useIsBranch(project, reference);
  const last = useLastCommit(project, reference, path);
  const text =
    file.data?.content != null ? decode(file.data.content) : undefined;
  const [content, setContent] = useState<string>();
  const current = content ?? text ?? "";
  useUnsavedChanges(content !== undefined && content !== text);
  if (file.isPending || branch.isPending || last.isPending)
    return <Loading variant="page" />;
  if (file.isError)
    return isNotFound(file.error) ? (
      <NotFound
        what="file"
        back={{
          href: link(project, "tree", reference),
          label: "Back to files",
        }}
      />
    ) : (
      <Retry error={file.error} refetch={file.refetch} />
    );
  if (branch.isError)
    return <Retry error={branch.error} refetch={branch.refetch} />;
  if (last.isError) return <Retry error={last.error} refetch={last.refetch} />;
  const name = path.split("/").at(-1) ?? path;
  const problem =
    file.data.content == null || file.data.size > EDIT_LIMIT
      ? "This file is " +
        format.number(file.data.size) +
        " bytes, larger than the 10 MiB the web editor can open. Edit it with Git instead."
      : text === null
        ? "Binary files can’t be edited in the browser. Download the file, change it and upload it with Git."
        : text !== undefined && isLfsPointer(text)
          ? "This file is stored with Git LFS. Edit it locally and push it with the Git LFS client."
          : undefined;
  if (problem)
    return (
      <>
        <Heading>{"Edit " + name}</Heading>
        <Panel className="grid justify-items-start gap-3">
          <p className="flex items-center gap-2 font-medium">
            <FileWarning size={18} aria-hidden />
            This file can’t be edited here
          </p>
          <p className="text-muted">{problem}</p>
          <Link
            className="text-accent hover:underline"
            href={link(project, "blob", reference, path)}
          >
            Back to the file
          </Link>
        </Panel>
      </>
    );
  return (
    <>
      <Heading>{"Edit " + name}</Heading>
      <p className="text-sm text-muted">
        <code className="font-mono">{path}</code> on{" "}
        <code className="font-mono">{reference}</code>
      </p>
      <div className="h-[min(60dvh,36rem)] overflow-hidden rounded-xl border border-line">
        <CodeEditor
          value={current}
          path={path}
          label={"Edit " + path}
          onChange={setContent}
        />
      </div>
      <p className="text-xs text-muted">
        Tab indents. Press Esc, then Tab, to move focus out of the editor.
      </p>
      <CommitForm
        current={reference}
        isBranch={branch.data}
        defaultMessage={"Update " + name}
        cancel={link(project, "blob", reference, path)}
        disabled={content === undefined || content === text}
        onCommit={async (target) => {
          await read(
            api.PUT("/api/v1/projects/{id}/repository/files/{path}", {
              params: { path: { id: String(project.id), path } },
              body: {
                branch: target.branch,
                start_branch: target.start_branch,
                commit_message: target.commit_message,
                content: current,
                last_commit_id: last.data ?? undefined,
              },
            }),
          );
          setContent(undefined);
          await finish(target, (to) => link(project, "blob", to, path));
        }}
      />
    </>
  );
}

function NewFile({
  project,
  reference,
  directory,
}: {
  project: Project;
  reference: string;
  directory: string;
}) {
  const finish = useFinish(project, reference);
  const branch = useIsBranch(project, reference);
  // `?file_name=` suggests a name, as in GitLab ("Add LICENSE").
  const suggested = useSearchParams().get("file_name") ?? "";
  const [name, setName] = useState(suggested);
  const [content, setContent] = useState("");
  useUnsavedChanges(name !== suggested || !!content);
  if (branch.isPending) return <Loading variant="page" />;
  if (branch.isError)
    return <Retry error={branch.error} refetch={branch.refetch} />;
  const path = joinPath(directory, name.trim());
  return (
    <>
      <Heading>New file</Heading>
      <label className="grid gap-1.5">
        <span className="font-medium">File name</span>
        <span className="flex min-w-0 items-center gap-2">
          {directory && (
            <code className="shrink-0 font-mono text-sm text-muted">
              {directory}/
            </code>
          )}
          <Input
            value={name}
            autoFocus
            className="font-mono"
            spellCheck={false}
            placeholder="File name, for example docs/notes.md"
            maxLength={1024}
            onChange={(event) => {
              setName(event.target.value);
            }}
          />
        </span>
      </label>
      <div className="h-[min(55dvh,32rem)] overflow-hidden rounded-xl border border-line">
        <CodeEditor
          value={content}
          path={name}
          label={"Content of " + (name || "the new file")}
          onChange={setContent}
        />
      </div>
      <CommitForm
        current={reference}
        isBranch={branch.data}
        defaultMessage={"Add new file" + (name.trim() ? " " + name.trim() : "")}
        cancel={link(project, "tree", reference, directory || undefined)}
        extraProblem={() => pathProblem(path)}
        onCommit={async (target) => {
          await read(
            api.POST("/api/v1/projects/{id}/repository/files/{path}", {
              params: { path: { id: String(project.id), path } },
              body: {
                branch: target.branch,
                start_branch: target.start_branch,
                commit_message: target.commit_message,
                content,
              },
            }),
          );
          setName("");
          setContent("");
          await finish(target, (to) => link(project, "blob", to, path));
        }}
      />
    </>
  );
}

/** Reads a file as base64 (the API's `encoding: base64`). */
function base64(file: File) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = typeof reader.result === "string" ? reader.result : "";
      resolve(result.slice(result.indexOf(",") + 1));
    };
    reader.onerror = () => {
      reject(reader.error ?? new Error("read failed"));
    };
    reader.readAsDataURL(file);
  });
}

function UploadFile({
  project,
  reference,
  directory,
}: {
  project: Project;
  reference: string;
  directory: string;
}) {
  const format = useFormat();
  const finish = useFinish(project, reference);
  const branch = useIsBranch(project, reference);
  const [file, setFile] = useState<File>();
  if (branch.isPending) return <Loading variant="page" />;
  if (branch.isError)
    return <Retry error={branch.error} refetch={branch.refetch} />;
  const path = joinPath(directory, file?.name ?? "");
  return (
    <>
      <Heading>Upload new file</Heading>
      <Panel className="grid gap-3">
        <label className="grid gap-1.5">
          <span className="flex items-center gap-2 font-medium">
            <Upload size={16} aria-hidden />
            File
          </span>
          <input
            type="file"
            className="text-sm file:mr-3 file:rounded-lg file:border file:border-line file:bg-panel file:px-3 file:py-2 file:font-medium"
            onChange={(event) => {
              setFile(event.target.files?.[0]);
            }}
          />
        </label>
        <p className="text-sm text-muted">
          {file
            ? "Uploads " +
              file.name +
              " (" +
              format.number(file.size) +
              " bytes) to " +
              (directory ? directory + "/" : "the repository root") +
              "."
            : "Choose a file of at most 10 MiB. Use Git LFS for larger files."}
        </p>
      </Panel>
      <CommitForm
        current={reference}
        isBranch={branch.data}
        submit="Upload file"
        defaultMessage={"Upload " + (file?.name ?? "new file")}
        cancel={link(project, "tree", reference, directory || undefined)}
        extraProblem={() =>
          !file
            ? "Choose a file to upload."
            : file.size > EDIT_LIMIT
              ? "The file is larger than 10 MiB. Use Git LFS for large files."
              : pathProblem(path)
        }
        onCommit={async (target) => {
          if (!file) return;
          await read(
            api.POST("/api/v1/projects/{id}/repository/files/{path}", {
              params: { path: { id: String(project.id), path } },
              body: {
                branch: target.branch,
                start_branch: target.start_branch,
                commit_message: target.commit_message,
                content: await base64(file),
                encoding: "base64",
              },
            }),
          );
          await finish(target, (to) => link(project, "blob", to, path));
        }}
      />
    </>
  );
}

function NewDirectory({
  project,
  reference,
  directory,
}: {
  project: Project;
  reference: string;
  directory: string;
}) {
  const finish = useFinish(project, reference);
  const branch = useIsBranch(project, reference);
  const [name, setName] = useState("");
  if (branch.isPending) return <Loading variant="page" />;
  if (branch.isError)
    return <Retry error={branch.error} refetch={branch.refetch} />;
  const folder = joinPath(directory, name.trim());
  return (
    <>
      <Heading>New directory</Heading>
      <Panel className="grid gap-3">
        <label className="grid gap-1.5">
          <span className="font-medium">Directory name</span>
          <Input
            value={name}
            autoFocus
            className="font-mono"
            spellCheck={false}
            maxLength={255}
            onChange={(event) => {
              setName(event.target.value);
            }}
          />
        </label>
        <p className="text-sm text-muted">
          Git doesn’t store empty directories: the directory is created with an
          empty <code className="font-mono">.gitkeep</code> file.
        </p>
      </Panel>
      <CommitForm
        current={reference}
        isBranch={branch.data}
        submit="Create directory"
        defaultMessage={
          "Add new directory" + (name.trim() ? " " + name.trim() : "")
        }
        cancel={link(project, "tree", reference, directory || undefined)}
        extraProblem={() =>
          !name.trim()
            ? "Enter a directory name."
            : pathProblem(joinPath(folder, ".gitkeep"))
        }
        onCommit={async (target) => {
          await read(
            api.POST("/api/v1/projects/{id}/repository/files/{path}", {
              params: {
                path: {
                  id: String(project.id),
                  path: joinPath(folder, ".gitkeep"),
                },
              },
              body: {
                branch: target.branch,
                start_branch: target.start_branch,
                commit_message: target.commit_message,
                content: "",
              },
            }),
          );
          await finish(target, (to) =>
            validParts(folder.split("/"))
              ? link(project, "tree", to, folder)
              : link(project, "tree", to),
          );
        }}
      />
    </>
  );
}
