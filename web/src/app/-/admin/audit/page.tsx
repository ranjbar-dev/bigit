import { AdminArea } from "@/features/admin/area";
import { Audit } from "@/features/admin/audit";

export const metadata = { title: "Audit events · Admin Area · BiGit" };
export default function Page() {
  return (
    <AdminArea title="Audit events">
      <Audit />
    </AdminArea>
  );
}
