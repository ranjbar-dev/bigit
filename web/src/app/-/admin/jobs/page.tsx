import { AdminArea } from "@/features/admin/area";
import { AdminCiList } from "@/features/ci/admin";

export const metadata = { title: "Jobs · Admin Area · BGit" };
export default function Page() {
  return (
    <AdminArea title="Jobs">
      <AdminCiList kind="jobs" />
    </AdminArea>
  );
}
