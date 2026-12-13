import { Restore } from "@/features/namespaces/settings";
export default async function Page({
  searchParams,
}: {
  searchParams: Promise<{ id?: string | string[] }>;
}) {
  const { id } = await searchParams;
  return (
    <Restore
      projectId={
        typeof id === "string" && /^\d{1,16}$/.test(id) ? id : undefined
      }
    />
  );
}
