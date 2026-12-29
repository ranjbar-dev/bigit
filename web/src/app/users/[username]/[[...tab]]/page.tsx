import { notFound, redirect } from "next/navigation";
import { UserProfile } from "@/features/people/profile";
import { profileHref, profileTab } from "@/features/people/model";

export default async function User({
  params,
}: {
  params: Promise<{ username: string; tab?: string[] }>;
}) {
  const { username, tab = [] } = await params;
  if (!/^[a-z0-9][a-z0-9_-]{0,62}$/.test(username) || tab.length > 1)
    notFound();
  if (!tab.length) redirect(profileHref(username));
  const page = profileTab(tab[0]);
  if (!page) notFound();
  return <UserProfile key={page} username={username} tab={page} />;
}
