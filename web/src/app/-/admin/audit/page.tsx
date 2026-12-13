import { AdminArea } from "@/features/admin/area";
import { Audit } from "@/features/admin/audit";
export default function Page() {
  return (
    <AdminArea title="Audit events">
      <Audit />
    </AdminArea>
  );
}
