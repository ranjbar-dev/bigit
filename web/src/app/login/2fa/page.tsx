import { Verify } from "@/features/auth/entry";

export const metadata = { title: "Two-factor authentication · BiGit" };
export default function LoginMfa() {
  return <Verify />;
}
