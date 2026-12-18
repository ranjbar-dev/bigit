import { AdminArea } from "@/features/admin/area";
import { AdminAi } from "@/features/ai/admin";

export const metadata = { title: "AI assist · Admin Area · BGit" };
export default function Page() {
  return (
    <AdminArea title="AI assist">
      <AdminAi />
    </AdminArea>
  );
}
