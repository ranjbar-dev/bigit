import { AdminArea } from "@/features/admin/area";
import { Variables } from "@/features/ci/variables";

export const metadata = { title: "CI/CD variables · Admin Area · BiGit" };
export default function Page() {
  return (
    <AdminArea title="CI/CD variables">
      <Variables scope={{ kind: "instance" }} />
    </AdminArea>
  );
}
