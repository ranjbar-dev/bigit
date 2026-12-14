"use client";
import { useId, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { FileText } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { failureText } from "@/features/content/ui";
import { api, read } from "@/lib/api/client";

export type TemplateKind = "issues" | "merge_requests";

/**
 * Whether choosing a template can replace the description right away: only
 * when nothing was typed, or the text is an unchanged template.
 */
export function needsConfirm(current: string, applied: string | undefined) {
  const text = current.trim();
  return text !== "" && text !== (applied ?? "").trim();
}

/**
 * GitLab's "Choose a template" select above a description. Hidden when the
 * project has no templates; asks before overwriting typed text.
 */
export function TemplatePicker({
  project,
  kind,
  description,
  onApply,
}: {
  project: number;
  kind: TemplateKind;
  description: string;
  onApply: (content: string) => void;
}) {
  const id = useId();
  const templates = useQuery({
    queryKey: ["templates", project, kind],
    staleTime: 60_000,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/templates/{type}", {
          params: { path: { id: String(project), type: kind } },
        }),
      ),
  });
  const [chosen, setChosen] = useState("");
  const [applied, setApplied] = useState<string>();
  const [pending, setPending] = useState<{ name: string; content: string }>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  if (!templates.data?.length) return null;
  function apply(content: string) {
    setApplied(content);
    setPending(undefined);
    onApply(content);
  }
  return (
    <div className="grid gap-2">
      <label htmlFor={id} className="flex items-center gap-1.5 font-medium">
        <FileText size={15} aria-hidden />
        Description template
      </label>
      <Select
        id={id}
        value={chosen}
        disabled={loading}
        className="sm:max-w-xs"
        onChange={(event) => {
          const key = event.target.value;
          setChosen(key);
          setError("");
          setPending(undefined);
          if (!key) return;
          setLoading(true);
          read(
            api.GET("/api/v1/projects/{id}/templates/{type}/{name}", {
              params: { path: { id: String(project), type: kind, name: key } },
            }),
          )
            .then((template) => {
              if (needsConfirm(description, applied))
                setPending({ name: template.name, content: template.content });
              else apply(template.content);
            })
            .catch((failure: unknown) => {
              setError(failureText(failure));
            })
            .finally(() => {
              setLoading(false);
            });
        }}
      >
        <option value="">Choose a template</option>
        {templates.data.map((template) => (
          <option key={template.key} value={template.key}>
            {template.name}
          </option>
        ))}
      </Select>
      {pending && (
        <div
          role="alertdialog"
          aria-labelledby={id + "-ask"}
          className="grid gap-2 rounded-lg border border-amber-500/40 bg-amber-500/5 p-3 text-sm"
        >
          <p id={id + "-ask"}>
            Replace the description with the {pending.name} template? The text
            you wrote is replaced.
          </p>
          <div className="flex gap-2">
            <Button
              type="button"
              className="h-8"
              onClick={() => {
                apply(pending.content);
              }}
            >
              Replace description
            </Button>
            <Button
              type="button"
              variant="ghost"
              className="h-8"
              onClick={() => {
                setPending(undefined);
                setChosen("");
              }}
            >
              Keep my text
            </Button>
          </div>
        </div>
      )}
      {error && (
        <p role="alert" className="text-sm text-red-700 dark:text-red-300">
          {error}
        </p>
      )}
    </div>
  );
}
