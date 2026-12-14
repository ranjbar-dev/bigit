"use client";
import { useAccount } from "@/features/auth/account";
import { REPOSITORY_DOCS } from "./constants";

/**
 * For administrators: the operations guide (docs/admin) in the source
 * repository. It is linked rather than rendered here.
 */
export function AdminGuide({
  pages,
}: {
  pages: readonly { file: string; title: string }[];
}) {
  const account = useAccount();
  if (!account.data?.is_admin || pages.length === 0) return null;
  return (
    <section
      aria-labelledby="admin-guide"
      className="grid gap-2 rounded-lg border border-line bg-panel p-4"
    >
      <h2 id="admin-guide" className="text-lg font-semibold">
        Administrator guide
      </h2>
      <p className="text-sm text-muted">
        Running the instance: backups, upgrades, monitoring, key rotation and
        runners. These pages are in the BiGit source repository.
      </p>
      <ul className="grid list-disc gap-1 pl-6">
        {pages.map((page) => (
          <li key={page.file}>
            <a
              href={REPOSITORY_DOCS + "admin/" + page.file}
              rel="noopener noreferrer"
              className="font-medium text-accent hover:underline"
            >
              {page.title}
            </a>
          </li>
        ))}
      </ul>
    </section>
  );
}
