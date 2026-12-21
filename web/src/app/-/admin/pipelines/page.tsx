import { AdminArea } from "@/features/admin/area";
import { AdminCiList } from "@/features/ci/admin";

export const metadata = { title: "Pipelines · Admin Area · BGit" };
export default function Page() {
  return (
    <AdminArea title="Pipelines">
      <AdminCiList kind="pipelines" />
    </AdminArea>
  );
}
