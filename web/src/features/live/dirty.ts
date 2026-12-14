import { hasUnsavedChanges } from "@/features/markdown/unsaved";

/**
 * Whether a refetch could disturb what the user is doing on the page: an
 * unsaved draft (editors, comment, description and wiki boxes register
 * through `useUnsavedChanges`), or typing in progress: focus in an editable
 * field under `root`. Search and filter boxes don't count (refetching is what
 * they ask for), nor do fields marked `data-live-ignore`.
 *
 * Comparing values with `defaultValue` is not used: React keeps the default
 * of controlled fields in step with their value, so it can neither see edits
 * there nor tell when an uncontrolled form was saved.
 */
export function pageDirty(root: ParentNode | null = document.body): boolean {
  if (hasUnsavedChanges()) return true;
  if (!root || typeof document === "undefined") return false;
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || !root.contains(active)) return false;
  if (active.closest("[data-live-ignore], [role=search]")) return false;
  if (active.isContentEditable) return true;
  if (active instanceof HTMLTextAreaElement)
    return !active.readOnly && !active.disabled;
  if (active instanceof HTMLSelectElement) return !active.disabled;
  if (active instanceof HTMLInputElement) {
    if (active.readOnly || active.disabled) return false;
    return ![
      "hidden",
      "search",
      "submit",
      "button",
      "reset",
      "file",
      "image",
      "checkbox",
      "radio",
      "range",
      "color",
    ].includes(active.type);
  }
  return false;
}
