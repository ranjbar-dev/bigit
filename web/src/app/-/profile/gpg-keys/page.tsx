import { Credentials } from "@/features/auth/credentials";

export const metadata = { title: "GPG Keys · User Settings · BGit" };
export default function Page() {
  return <Credentials kind="gpg" />;
}
