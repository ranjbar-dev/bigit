"use client";
import { useState } from "react";
import { ExternalLink, ShieldCheck } from "lucide-react";
import { Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore, usePages } from "@/features/shared/pages";
import type { Project } from "@/features/issues/model";
import { api } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { SeverityBadge } from "./badges";
import {
  SEVERITIES,
  SEVERITY_LABEL,
  type Severity,
  type Vulnerability,
} from "./model";

/** `severity=` of the findings API: empty (all) or a comma-separated subset. */
export function severityParam(selected: Severity[]) {
  if (!selected.length || selected.length === SEVERITIES.length)
    return undefined;
  return SEVERITIES.filter((severity) => selected.includes(severity)).join(",");
}

/** Only `https` references become links (the server already keeps only those). */
export function safeReference(url: string | null | undefined) {
  if (!url) return undefined;
  try {
    return new URL(url).protocol === "https:" ? url : undefined;
  } catch {
    return undefined;
  }
}

/**
 * The findings of a scanned tag (most severe first), filtered by severity and
 * keyset paged with "Load more".
 */
export function VulnerabilityList({
  project,
  repository,
  tag,
  digest,
}: {
  project: Project;
  repository: number;
  tag: string;
  digest?: string;
}) {
  const [selected, setSelected] = useState<Severity[]>([]);
  const severity = severityParam(selected);
  const findings = usePages<Vulnerability>(
    [
      "registry",
      project.id,
      repository,
      "tag",
      tag,
      "vulnerabilities",
      digest ?? "",
      severity ?? "",
    ],
    (query) =>
      api.GET(
        "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}/vulnerabilities",
        {
          params: {
            path: { id: String(project.id), repository_id: repository, tag },
            query: { ...query, severity, digest },
          },
        },
      ),
  );
  return (
    <div className="grid min-w-0 gap-3">
      <fieldset className="flex flex-wrap items-center gap-2">
        <legend className="sr-only">Filter by severity</legend>
        <span aria-hidden className="text-xs font-semibold text-muted">
          Severity
        </span>
        {SEVERITIES.map((value) => {
          const on = selected.includes(value);
          return (
            <label
              key={value}
              className={cn(
                "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-full border px-3 text-xs font-medium has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-indigo-600",
                on
                  ? "border-indigo-600 bg-indigo-50 text-indigo-800 dark:border-indigo-400 dark:bg-indigo-400/10 dark:text-indigo-200"
                  : "border-line hover:bg-zinc-100 dark:hover:bg-zinc-800",
              )}
            >
              <input
                type="checkbox"
                className="sr-only"
                checked={on}
                onChange={() => {
                  setSelected((current) =>
                    on
                      ? current.filter((item) => item !== value)
                      : [...current, value],
                  );
                }}
              />
              {on && <span aria-hidden>✓</span>}
              {SEVERITY_LABEL[value]}
            </label>
          );
        })}
      </fieldset>
      {findings.isPending ? (
        <Loading />
      ) : findings.isError ? (
        <Retry error={findings.error} refetch={findings.refetch} />
      ) : findings.items.length ? (
        <>
          <div className="relative overflow-x-auto rounded-lg border border-line">
            <table className="w-full min-w-[40rem] text-sm">
              <caption className="sr-only">Vulnerabilities</caption>
              <thead className="border-b border-line text-left text-xs text-muted">
                <tr>
                  <th className="p-2.5 font-semibold">Severity</th>
                  <th className="p-2.5 font-semibold">Vulnerability</th>
                  <th className="p-2.5 font-semibold">Package</th>
                  <th className="p-2.5 font-semibold">Installed</th>
                  <th className="p-2.5 font-semibold">Fixed in</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-line">
                {findings.items.map((finding, index) => {
                  const href = safeReference(finding.url);
                  return (
                    <tr
                      key={
                        finding.vulnerability_id +
                        "\u0000" +
                        finding.package_name +
                        "\u0000" +
                        String(index)
                      }
                    >
                      <td className="p-2.5 align-top">
                        <SeverityBadge severity={finding.severity} />
                      </td>
                      <td className="p-2.5 align-top">
                        <div className="grid gap-0.5">
                          {href ? (
                            <a
                              href={href}
                              target="_blank"
                              rel="noopener noreferrer nofollow"
                              className="inline-flex items-center gap-1 font-mono font-semibold text-accent hover:underline"
                            >
                              {finding.vulnerability_id}
                              <ExternalLink aria-hidden size={12} />
                              <span className="sr-only">
                                (opens in a new tab)
                              </span>
                            </a>
                          ) : (
                            <span className="font-mono font-semibold">
                              {finding.vulnerability_id}
                            </span>
                          )}
                          {finding.title && (
                            <span className="text-xs text-muted wrap-anywhere">
                              {finding.title}
                            </span>
                          )}
                        </div>
                      </td>
                      <td className="p-2.5 align-top">
                        <span className="font-mono wrap-anywhere">
                          {finding.package_name}
                        </span>
                        {finding.target && (
                          <span className="block text-xs text-muted wrap-anywhere">
                            {finding.target}
                          </span>
                        )}
                      </td>
                      <td className="p-2.5 align-top font-mono text-xs wrap-anywhere">
                        {finding.installed_version ?? "—"}
                      </td>
                      <td className="p-2.5 align-top font-mono text-xs wrap-anywhere">
                        {finding.fixed_version ?? (
                          <span className="font-sans text-muted">
                            No fix yet
                          </span>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          <LoadMore list={findings} />
        </>
      ) : (
        <p className="flex items-center gap-2 rounded-lg border border-line p-4 text-muted">
          <ShieldCheck
            aria-hidden
            size={18}
            className="text-emerald-700 dark:text-emerald-400"
          />
          {severity
            ? "No vulnerabilities with the selected severities."
            : "No vulnerabilities were found."}
        </p>
      )}
    </div>
  );
}
