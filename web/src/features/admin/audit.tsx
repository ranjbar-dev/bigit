"use client";
import { UserLink } from "@/features/shared/avatar";
import { useFormat } from "@/features/shared/format";
import { useState } from "react";
import { z } from "zod";
import { api, read, type Models } from "@/lib/api/client";
import { Input, Select } from "@/components/ui/input";
import { Form, Field, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { usePages, LoadMore } from "@/features/shared/pages";

const date = z.union([
  z.literal("").transform(() => undefined),
  z.iso
    .datetime({ local: true })
    .transform((value) => new Date(value).toISOString()),
]);
export const auditFilter = z
  .object({
    actor: z.union([
      z.literal("").transform(() => undefined),
      z.coerce.number().int().positive(),
    ]),
    action: z
      .string()
      .trim()
      .max(128)
      .transform((v) => v || undefined),
    from: date,
    to: date,
  })
  .refine(
    ({ from, to }) => !from || !to || from <= to,
    "Start time must come before end time.",
  );
type Filters = Partial<z.infer<typeof auditFilter>>;
function Events({ filters }: { filters: Filters }) {
  const format = useFormat();
  const events = usePages<Models["AuditEvent"]>(
    ["admin", "events", filters],
    (query) =>
      api.GET("/api/v1/admin/audit_events", {
        params: { query: { ...query, ...filters } },
      }),
    { scope: 2 },
  );
  if (events.error)
    return <Retry error={events.error} refetch={events.refetch} />;
  if (events.isPending) return <Loading variant="page" />;
  return (
    <Panel className="grid gap-4">
      {!events.items.length && <p>No matching audit events.</p>}
      <ul aria-busy={events.isPlaceholderData} className="divide-y divide-line">
        {events.items.map((event) => (
          <li key={event.id} className="grid gap-1 py-3 wrap-anywhere">
            <div className="flex flex-wrap justify-between gap-2">
              <strong>{event.action}</strong>
              <time className="text-muted" dateTime={event.occurred_at}>
                {format.dateTime(event.occurred_at)}
              </time>
            </div>
            <span>
              {event.actor ? (
                <UserLink user={event.actor} username />
              ) : event.actor_id ? (
                "User #" + String(event.actor_id)
              ) : (
                "System"
              )}{" "}
              · {event.entity_type}{" "}
              {event.entity_id ? "#" + String(event.entity_id) : ""}
            </span>
            <details>
              <summary className="cursor-pointer text-accent">
                Event details
              </summary>
              <pre className="mt-2 rounded-lg border border-line p-3 text-xs whitespace-pre-wrap">
                {JSON.stringify(event, null, 2)}
              </pre>
            </details>
          </li>
        ))}
      </ul>
      <LoadMore list={events} />
      <Form
        className="flex flex-wrap items-end"
        submit="Download events"
        onSave={async (fields) => {
          const format = z.enum(["csv", "json"]).parse(fields.format);
          const blob = await read(
            api.GET("/api/v1/admin/audit_events", {
              params: { query: { ...filters, format, per_page: 100 } },
              parseAs: "blob",
            }),
          );
          const href = URL.createObjectURL(blob);
          const link = document.createElement("a");
          link.download = "audit-events." + format;
          link.href = href;
          link.click();
          setTimeout(() => {
            URL.revokeObjectURL(href);
          }, 1000);
        }}
      >
        <Field label="Export format" hint="Up to 100 most recent matches.">
          <Select name="format">
            <option value="csv">CSV</option>
            <option value="json">JSON</option>
          </Select>
        </Field>
      </Form>
    </Panel>
  );
}
export function Audit() {
  const [filters, setFilters] = useState<Filters>({});
  return (
    <>
      <Panel>
        <Form
          submit="Apply filters"
          className="sm:grid-cols-2"
          onSave={(fields) => {
            return Promise.resolve().then(() => {
              setFilters(auditFilter.parse(fields));
            });
          }}
        >
          <Field label="Actor ID">
            <Input name="actor" type="number" min="1" />
          </Field>
          <Field label="Action">
            <Input name="action" maxLength={128} />
          </Field>
          <Field label="From">
            <Input type="datetime-local" name="from" />
          </Field>
          <Field label="To">
            <Input type="datetime-local" name="to" />
          </Field>
        </Form>
      </Panel>
      <Events filters={filters} />
    </>
  );
}
