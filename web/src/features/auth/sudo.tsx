import { z } from "zod";
import { api, complete } from "@/lib/api/client";
import { Input } from "@/components/ui/input";
import { Field } from "@/features/shared/form";
export function CurrentPassword() {
  return (
    <Field
      label="Current password"
      hint="Confirm your password to authorize this change."
    >
      <Input
        required
        type="password"
        name="password"
        maxLength={128}
        autoComplete="current-password"
      />
    </Field>
  );
}
export async function sudo(input: unknown) {
  const password = z.string().min(1).max(128).parse(input);
  await complete(api.POST("/api/v1/auth/sudo", { body: { password } }));
}
