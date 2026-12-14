import { AdminArea } from "@/features/admin/area";
import { AdminAi } from "@/features/ai/admin";
export default function Page() {
  return (
    <AdminArea title="AI assist">
      <AdminAi />
    </AdminArea>
  );
}
