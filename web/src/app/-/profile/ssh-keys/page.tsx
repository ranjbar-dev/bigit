import { Credentials } from "@/features/auth/credentials";

export const metadata = { title: "SSH Keys · User Settings · BiGit" };
export default function Page() {
  return <Credentials kind="ssh" />;
}
