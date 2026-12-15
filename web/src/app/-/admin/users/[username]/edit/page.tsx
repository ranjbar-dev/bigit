import { AdminArea } from "@/features/admin/area";
import { UserEdit } from "@/features/admin/users/detail";

type Props = { params: Promise<{ username: string }> };

export async function generateMetadata({ params }: Props) {
  const username = decodeURIComponent((await params).username);
  return { title: "Edit · " + username + " · Users · Admin Area · BiGit" };
}

export default async function Page({ params }: Props) {
  const username = decodeURIComponent((await params).username);
  return (
    <AdminArea title={"Edit user @" + username}>
      <UserEdit username={username} />
    </AdminArea>
  );
}
