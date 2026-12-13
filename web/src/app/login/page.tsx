import { KeyRound, LockKeyhole } from "lucide-react";
import { Button } from "@/components/ui/button";
export default function Login() {
  return (
    <section
      aria-labelledby="heading"
      className="w-full max-w-[402px] rounded-2xl border border-line bg-panel p-6 shadow-sm sm:p-9"
    >
      <div className="mb-6 inline-flex rounded-xl bg-indigo-50 p-3 text-accent dark:bg-indigo-400/10">
        <LockKeyhole aria-hidden />
      </div>
      <h1 id="heading" className="text-2xl font-semibold tracking-tight">
        Sign in to BiGit
      </h1>
      <p className="mt-2 text-muted">
        Use your invitation to set up an account.
      </p>
      <fieldset disabled className="mt-7 grid gap-5">
        <label className="grid gap-2 font-medium">
          Username or email
          <input
            autoComplete="username"
            className="h-10 rounded-lg border border-line bg-zinc-50 px-3 dark:bg-zinc-900"
          />
        </label>
        <label className="grid gap-2 font-medium">
          Password
          <input
            type="password"
            autoComplete="current-password"
            className="h-10 rounded-lg border border-line bg-zinc-50 px-3 dark:bg-zinc-900"
          />
        </label>
        <Button disabled>Sign in</Button>
        <Button disabled variant="outline">
          <KeyRound />
          Sign in with a passkey
        </Button>
      </fieldset>
      <p className="mt-5 text-center text-xs text-muted">
        Sign-in is unavailable on this build.
      </p>
    </section>
  );
}
