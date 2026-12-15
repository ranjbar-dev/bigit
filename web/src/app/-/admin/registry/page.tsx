import { AdminArea } from "@/features/admin/area";
import { AdminRegistry } from "@/features/registry/keys";

export const metadata = { title: "Container registry · Admin Area · BiGit" };
export default function Page() {
  return (
    <AdminArea title="Container registry">
      <AdminRegistry />
    </AdminArea>
  );
}
