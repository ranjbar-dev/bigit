import { Sessions } from "@/features/auth/security";

export const metadata = { title: "Active sessions · User Settings · BiGit" };
export default function Page() {
  return <Sessions />;
}
