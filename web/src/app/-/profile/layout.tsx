import type { ReactNode } from "react";
import { ProfileLayout } from "@/features/profile/layout";
export default function Layout({ children }: { children: ReactNode }) {
  return <ProfileLayout>{children}</ProfileLayout>;
}
