import { Credentials } from "@/features/auth/credentials";

export const metadata = { title: "Access tokens · User Settings · BiGit" };
export default function Page() {
  return <Credentials kind="tokens" />;
}
