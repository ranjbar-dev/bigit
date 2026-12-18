import { Verify } from "@/features/auth/entry";

export const metadata = { title: "Two-factor authentication · BGit" };
export default function LoginMfa() {
  return <Verify />;
}
