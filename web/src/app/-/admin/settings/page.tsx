import { AdminArea, InstanceSettings } from "@/features/admin/area";

export const metadata = { title: "Instance settings · Admin Area · BGit" };
export default function Page() {
  return (
    <AdminArea title="Instance settings">
      <InstanceSettings />
    </AdminArea>
  );
}
