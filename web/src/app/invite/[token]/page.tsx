import { notFound } from "next/navigation";
import { Accept } from "@/features/auth/entry";
export const metadata = { title: "Accept invitation · BiGit" };
export default async function Invite({
  params,
}: {
  params: Promise<{ token: string }>;
}) {
  const { token } = await params;
  if (!/^[A-Za-z0-9_-]{16,256}$/.test(token)) notFound();
  return <Accept token={token} />;
}
