import { AdminArea } from "@/features/admin/area";
import { Runners } from "@/features/ci/runners";

export const metadata = { title: "Runners · Admin Area · BiGit" };
export default function Page() {
  return (
    <AdminArea title="Runners">
      <Runners scope={{ kind: "instance" }} headingLevel={2} />
    </AdminArea>
  );
}
