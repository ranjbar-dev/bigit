"use client";
import type { ComponentProps } from "react";
import type { Models } from "@/lib/api/client";
import { Select } from "@/components/ui/input";

/** A place projects can be in: a group, or the viewer's own `/<username>`. */
export type Namespace = { id: number; path: string };

export function ownNamespace(
  user: Models["User"] | undefined,
): Namespace | undefined {
  return user?.namespace_id == null
    ? undefined
    : { id: user.namespace_id, path: user.username.toLowerCase() };
}

/** Picks where a project belongs, with people apart from groups as in GitLab. */
export function NamespaceSelect({
  own,
  groups,
  defaultValue = "",
  ...field
}: {
  own?: Namespace;
  groups: Models["Group"][];
  /** `Field` adds the control's id and description. */
} & ComponentProps<typeof Select>) {
  return (
    <Select {...field} name="namespace_id" defaultValue={defaultValue} required>
      <option value="" disabled>
        Select a namespace
      </option>
      {own && (
        <optgroup label="Personal">
          <option value={own.id}>{own.path}</option>
        </optgroup>
      )}
      {groups.length > 0 && (
        <optgroup label="Groups">
          {groups.map((group) => (
            <option key={group.id} value={group.namespace_id}>
              {group.full_path}
            </option>
          ))}
        </optgroup>
      )}
    </Select>
  );
}
