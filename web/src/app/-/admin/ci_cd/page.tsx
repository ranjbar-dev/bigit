import { AdminArea } from "@/features/admin/area";
import { Variables } from "@/features/ci/variables";
export default function Page() {
  return (
    <AdminArea title="CI/CD variables">
      <Variables scope={{ kind: "instance" }} />
    </AdminArea>
  );
}
