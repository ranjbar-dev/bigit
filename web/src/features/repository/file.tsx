"use client";
import { useFormat } from "@/features/shared/format";
import { useState } from "react";
import Image from "next/image";
import Link from "next/link";
import { useTheme } from "next-themes";
import { useQuery } from "@tanstack/react-query";
import { Download } from "lucide-react";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Panel, Retry, Alert } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { BlobActions, LfsNotice } from "@/features/editor/actions";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { link, type Browse } from "./model";

const sources = {
  zip: "/api/v1/projects/{id}/repository/archive.zip",
  "tar.gz": "/api/v1/projects/{id}/repository/archive.tar.gz",
  SHA256SUMS: "/api/v1/projects/{id}/repository/checksums",
} as const;

export function DownloadFile({
  project,
  revision,
  path,
  format,
}: { format?: keyof typeof sources } & Browse) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function save() {
    setBusy(true);
    setError("");
    try {
      const id = String(project.id);
      const blob = format
        ? await read(
            api.GET(sources[format], {
              params: { path: { id }, query: { sha: revision } },
              parseAs: "blob",
            }),
          )
        : await read(
            api.GET("/api/v1/projects/{id}/repository/files/{path}/raw", {
              params: { path: { id, path }, query: { ref: revision } },
              parseAs: "blob",
            }),
          );
      const a = document.createElement("a");
      a.download = !format
        ? (path.split("/").at(-1) ?? "download")
        : format === "SHA256SUMS"
          ? format
          : (project.full_path.split("/").at(-1) ?? "archive") + "." + format;
      const url = URL.createObjectURL(
        blob.slice(0, blob.size, "application/octet-stream"),
      );
      a.href = url;
      a.click();
      setTimeout(() => {
        URL.revokeObjectURL(url);
      }, 30000);
    } catch (e) {
      setError(
        format === "SHA256SUMS" && e instanceof ApiFailure && e.status === 422
          ? "Integrity check failed: a stored file does not match its Git object ID. Contact an administrator."
          : "Download failed. Try again.",
      );
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <Button
        variant="outline"
        disabled={busy}
        onClick={() => {
          void save();
        }}
      >
        <Download />
        {busy ? "Downloading…" : (format ?? "Download raw")}
      </Button>
      {error && <Alert>{error}</Alert>}
    </>
  );
}
export function decode(content: string) {
  try {
    const bytes = Uint8Array.from(atob(content), (c) => c.charCodeAt(0));
    if (bytes.includes(0)) return null;
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}
export function Source({
  file,
  text,
}: {
  file: Pick<Models["RepositoryFile"], "id" | "path">;
  text: string;
}) {
  const dark = useTheme().resolvedTheme === "dark";
  const [limit, setLimit] = useState(2000);
  const lines = text.split(/\r?\n/);
  if (lines.at(-1) === "") lines.pop();
  const tokens = useQuery({
    queryKey: ["syntax", file.id, file.path, dark],
    enabled:
      text.length < 150000 &&
      lines.length < 3000 &&
      lines.every((line) => line.length < 3000),
    queryFn: async () =>
      (await import("./highlight")).highlight(file.path, text, dark),
    retry: false,
  });
  if (!lines.length) return <p className="p-5 text-muted">Empty file</p>;
  return (
    <>
      <pre
        tabIndex={0}
        aria-label="File contents"
        id="source"
        className="overflow-auto py-3 text-[13px] leading-6"
      >
        <code>
          {lines.slice(0, limit).map((line, i) => {
            const anchor = "L" + String(i + 1);
            return (
              <span
                id={anchor}
                className="block w-max min-w-full target:bg-amber-400/20"
                key={i}
              >
                <a
                  href={"#" + anchor}
                  className="mr-4 inline-block w-14 select-none border-r border-line pr-3 text-right text-muted hover:text-accent"
                >
                  {i + 1}
                </a>
                {tokens.data?.[i]?.map((token) => (
                  <span key={token.offset} style={{ color: token.color }}>
                    {token.content}
                  </span>
                )) ?? line}
              </span>
            );
          })}
        </code>
      </pre>
      {limit < lines.length && (
        <Button
          variant="outline"
          onClick={() => {
            setLimit(limit + 2000);
          }}
        >
          Show more lines
        </Button>
      )}
    </>
  );
}
function Contents({
  file,
  raw,
}: {
  file: Models["RepositoryFile"];
  raw: boolean;
}) {
  if (file.content == null)
    return (
      <p className="p-5 text-muted">
        This file exceeds the preview limit. Download the raw file to view it.
      </p>
    );
  if (!raw && file.rendered_html != null)
    return (
      <article>
        <RenderedMarkdown
          html={file.rendered_html}
          className="overflow-auto p-5 sm:p-7"
        />
      </article>
    );
  const ext = /\.(png|jpe?g|gif|webp|avif)$/i
    .exec(file.path)?.[1]
    .toLowerCase();
  if (!raw && ext)
    return (
      <Image
        unoptimized
        alt={file.path}
        width={1024}
        height={768}
        className="mx-auto h-auto max-h-[65vh] w-auto object-contain"
        src={
          "data:image/" +
          (ext === "jpg" ? "jpeg" : ext) +
          ";base64," +
          file.content
        }
      />
    );
  const text = decode(file.content);
  if (text === null)
    return (
      <p className="p-5 text-muted">
        Binary file. Download the raw file to view its contents.
      </p>
    );
  return (
    <>
      <LfsNotice text={text} />
      <Source file={file} text={text} />
    </>
  );
}
export function FileView({
  browse,
  preview = false,
  raw = false,
}: {
  browse: Browse;
  preview?: boolean;
  raw?: boolean;
}) {
  const { project, path, revision } = browse;
  const format = useFormat();
  const file = useQuery({
    queryKey: ["file", project.id, revision, path],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/files/{path}", {
          params: {
            path: { id: String(project.id), path },
            query: { ref: revision },
          },
        }),
      ),
  });
  if (file.isPending) return <Loading variant="page" />;
  if (file.error) return <Retry error={file.error} refetch={file.refetch} />;
  return (
    <Panel className="overflow-hidden p-0 sm:p-0">
      <div className="flex flex-wrap items-center gap-3 border-b border-line p-3">
        <Link
          aria-label={
            preview
              ? (path.split("/").at(-1) ?? path) + ": view source"
              : undefined
          }
          className="font-semibold wrap-anywhere hover:underline"
          href={link(project, "blob", revision, path)}
        >
          {path.split("/").at(-1)}
        </Link>
        <span className="mr-auto text-xs text-muted">
          {format.number(file.data.size)} bytes
        </span>
        {!preview && (
          <>
            <Link
              className="text-accent hover:underline"
              href={link(project, "commits", revision, path)}
            >
              History
            </Link>
            <Link
              className="text-accent hover:underline"
              href={link(project, "blame", revision, path)}
            >
              Blame
            </Link>
            <Link
              className="text-accent hover:underline"
              href={link(project, raw ? "blob" : "raw", revision, path)}
            >
              {raw ? "Preview" : "Raw"}
            </Link>
            <DownloadFile {...browse} />
            <BlobActions browse={browse} file={file.data} />
          </>
        )}
      </div>
      <Contents file={file.data} raw={raw} />
      {!preview && file.data.sha256 && (
        <p className="border-t border-line p-3 text-xs text-muted">
          SHA-256{" "}
          <code className="select-all wrap-anywhere">{file.data.sha256}</code>
        </p>
      )}
    </Panel>
  );
}
