import Link from "next/link";
import { Button } from "@/components/ui/button";
import { AdminArea } from "@/features/admin/area";
import { UsersList } from "@/features/admin/users/list";

export const metadata = { title: "Users · Admin Area · BiGit" };

// The management list is the page; inviting is the secondary "New user" action.
export default function Page() {
  return (
    <AdminArea
      title="Users"
      actions={
        <Button asChild>
          <Link href="/-/admin/users/new">New user</Link>
        </Button>
      }
    >
      <UsersList />
    </AdminArea>
  );
}
