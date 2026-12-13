"use client";
import { useState } from "react";
import { api, read, type Models } from "@/lib/api/client";
import { CurrentPassword, sudo } from "@/features/auth/sudo";
import { Form } from "@/features/shared/form";
import { Policy, policyFields } from "./area";

export function GroupSecurity({ group }: { group: Models["Group"] }) {
  const [saved, setSaved] = useState<Models["GroupSecurity"]>();
  const [editing, setEditing] = useState(false);
  return (
    <details
      onToggle={(e) => {
        setEditing(e.currentTarget.open);
      }}
      className="border-t border-line pt-4"
    >
      <summary className="cursor-pointer font-medium">Group security</summary>
      {editing && (
        <Form
          key={JSON.stringify(saved)}
          submit="Save group policy"
          className="mt-5 max-w-xl"
          onSave={async (fields) => {
            const body = policyFields.parse(fields);
            await sudo(fields.password);
            setSaved(
              await read(
                api.PATCH("/api/v1/groups/{id}", {
                  params: { path: { id: group.id } },
                  body,
                }),
              ),
            );
          }}
        >
          <Policy value={saved ?? group} />
          <CurrentPassword />
          {saved && <p role="status">Group policy updated.</p>}
        </Form>
      )}
    </details>
  );
}
