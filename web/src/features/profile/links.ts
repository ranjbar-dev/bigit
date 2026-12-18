import {
  Bell,
  Bot,
  Fingerprint,
  KeyRound,
  Laptop,
  LockKeyhole,
  Palette,
  Send,
  ShieldCheck,
  Ticket,
  UserCog,
  UserRound,
} from "lucide-react";
import type { Models } from "@/lib/api/client";

/** User settings pages, in GitLab's "User settings" order. */
const all = [
  {
    href: "/-/profile",
    icon: UserRound,
    label: "Profile",
    menu: "Edit profile",
  },
  {
    href: "/-/profile/account",
    icon: UserCog,
    label: "Account",
    menu: "Account",
  },
  {
    href: "/-/profile/password",
    icon: LockKeyhole,
    label: "Password",
    menu: "Password",
  },
  {
    href: "/-/profile/appearance",
    icon: Palette,
    label: "Preferences",
    menu: "Preferences",
  },
  {
    href: "/-/profile/notifications",
    icon: Bell,
    label: "Notifications",
    menu: "Notifications",
  },
  {
    href: "/-/profile/telegram",
    icon: Send,
    label: "Telegram",
    menu: "Telegram",
  },
  {
    href: "/-/profile/tokens",
    icon: Ticket,
    label: "Access tokens",
    menu: "Access tokens",
  },
  {
    href: "/-/profile/mcp",
    icon: Bot,
    label: "MCP server",
    menu: "MCP server",
  },
  {
    href: "/-/profile/ssh-keys",
    icon: KeyRound,
    label: "SSH keys",
    menu: "SSH keys",
  },
  {
    href: "/-/profile/gpg-keys",
    icon: Fingerprint,
    label: "GPG keys",
    menu: "GPG keys",
  },
  {
    href: "/-/profile/security",
    icon: ShieldCheck,
    label: "Security",
    menu: "Security",
  },
  {
    href: "/-/profile/sessions",
    icon: Laptop,
    label: "Active sessions",
    menu: "Active sessions",
  },
] as const;

export type ProfileLink = (typeof all)[number];

/** While 2FA enrollment is required, only the Security page is reachable. */
export function profileLinks(
  user: Pick<Models["User"], "enrollment_required" | "impersonator_id">,
): readonly ProfileLink[] {
  return user.enrollment_required && user.impersonator_id == null
    ? all.filter((link) => link.href === "/-/profile/security")
    : all;
}
