import { notFound } from "next/navigation";
import { Overview } from "@/features/namespaces/resources";
export default async function Resource({
  params,
}: {
  params: Promise<{ path: string[] }>;
}) {
  const { path } = await params;
  const members = path.slice(-3).join("/") === "-/settings/members";
  const settings = path.slice(-3).join("/") === "-/settings/general";
  const parts = members || settings ? path.slice(0, -3) : path;
  if (
    !parts.length ||
    parts.length > 11 ||
    parts.some((part) => !/^[a-z0-9][a-z0-9_-]{0,62}$/.test(part))
  )
    notFound();
  return (
    <Overview path={parts.join("/")} members={members} settings={settings} />
  );
}
