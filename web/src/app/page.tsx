import { Dashboard } from "@/features/namespaces/resources";
export default async function Home({
  searchParams,
}: {
  searchParams: Promise<{ tab?: string | string[] }>;
}) {
  const { tab } = await searchParams;
  const name = typeof tab === "string" ? tab : undefined;
  return <Dashboard key={name ?? "all"} kind="project" tab={name} />;
}
