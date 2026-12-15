import { GroupRestore } from "@/features/namespaces/group_settings";
export default async function Page({
  searchParams,
}: {
  searchParams: Promise<{ id?: string | string[] }>;
}) {
  const { id } = await searchParams;
  return (
    <GroupRestore
      groupId={typeof id === "string" && /^\d{1,16}$/.test(id) ? id : undefined}
    />
  );
}
