import { Credentials } from "@/features/auth/credentials";

export const metadata = { title: "SSH Keys · User Settings · BGit" };
export default function Page() {
  return <Credentials kind="ssh" />;
}
