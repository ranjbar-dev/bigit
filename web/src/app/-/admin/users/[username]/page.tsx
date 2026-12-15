import { AdminArea } from "@/features/admin/area";
import { UserDetail } from "@/features/admin/users/detail";

type Props = { params: Promise<{ username: string }> };

export async function generateMetadata({ params }: Props) {
  const username = decodeURIComponent((await params).username);
  return { title: username + " · Users · Admin Area · BiGit" };
}

export default async function Page({ params }: Props) {
  const username = decodeURIComponent((await params).username);
  return (
    <AdminArea title={"User @" + username}>
      <UserDetail username={username} />
    </AdminArea>
  );
}
