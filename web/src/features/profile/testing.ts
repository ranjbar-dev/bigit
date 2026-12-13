import type { Models } from "@/lib/api/client";

/** Builds a complete current-user record for component tests. */
export function makeUser(extra: Partial<Models["User"]> = {}): Models["User"] {
  return {
    id: 4,
    username: "ada",
    name: "Ada Lovelace",
    email: "ada@example.org",
    is_admin: false,
    default_visibility: "private",
    enrollment_required: false,
    totp_enabled: true,
    theme: "system",
    locale: "en",
    avatar_path: null,
    ...extra,
  };
}
