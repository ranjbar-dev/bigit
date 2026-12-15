import { z } from "zod";
import { ApiFailure } from "@/lib/api/client";
export const slug = z
  .string()
  .regex(
    /^[a-z0-9][a-z0-9_-]{0,62}$/,
    "Use a lowercase path starting with a letter or number, followed by lowercase letters, numbers, underscores or hyphens.",
  );
export const id = z.coerce
  .number()
  .int()
  .positive()
  .max(Number.MAX_SAFE_INTEGER);
const common = z.object({
  name: z.string().trim().min(1).max(128),
  path: slug,
});
export const projectSchema = common.extend({
  namespace_id: id,
  visibility: z.enum(["private", "internal"]),
});

/** A form's message for a 409: the server's detail, else `message`. */
export function conflict(message: string) {
  return (failure: unknown) =>
    failure instanceof ApiFailure && failure.status === 409
      ? (failure.detail ?? message)
      : undefined;
}
