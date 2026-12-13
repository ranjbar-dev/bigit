"use client";
import { useState, useEffect, type ReactNode } from "react";
import { Command } from "cmdk";
import {
  GitBranch,
  BookOpen,
  FolderGit2,
  LogIn,
  LogOut,
  Moon,
  PanelLeft,
  Search,
  Sun,
  Monitor,
  Users,
  ShieldCheck,
  KeyRound,
  Fingerprint,
  Ticket,
  Folders,
  UserPlus,
  Settings,
  ScrollText,
  Laptop,
  Plus,
  Menu,
  X,
} from "lucide-react";
import {
  QueryClient,
  QueryClientProvider,
  useQuery,
  skipToken,
} from "@tanstack/react-query";
import { useTheme } from "next-themes";
import { usePathname } from "next/navigation";
import { Button } from "@/components/ui/button";
import { link } from "@/features/repository/model";
import { api, complete, ApiFailure, type Models } from "@/lib/api/client";
import { useAccount } from "@/features/auth/account";
import { isPublicEntry } from "@/lib/public-entry";
import {
  Alert,
  Retry,
  Skeleton,
  ReadOnlySession,
} from "@/features/shared/form";
import { cn } from "@/lib/utils";
import Link from "next/link";

export function Shell({ children }: { children: ReactNode }) {
  const [client] = useState(
    () =>
      new QueryClient({
        defaultOptions: { queries: { retry: false, staleTime: 10000 } },
      }),
  );
  return (
    <QueryClientProvider client={client}>
      <Workspace>{children}</Workspace>
    </QueryClientProvider>
  );
}

function Workspace({ children }: { children: ReactNode }) {
  const pathname = usePathname();
  const isEntry = isPublicEntry(pathname);
  const account = useAccount(!isEntry);
  const user = isEntry ? undefined : account.data;
  const [open, setOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [compact, setCompact] = useState(false);
  const [mobile, setMobile] = useState(false);
  const [failed, setFailed] = useState(false);
  const { resolvedTheme, setTheme } = useTheme();
  const impersonating = user?.impersonator_id != null;
  const needsEnrollment =
    !impersonating &&
    user?.enrollment_required &&
    pathname !== "/-/profile/security";
  useEffect(() => {
    if (needsEnrollment) location.replace("/-/profile/security?enforce=1");
  }, [needsEnrollment]);
  const unauthorized =
    account.error instanceof ApiFailure && account.error.status === 401;
  useEffect(() => {
    if (!isEntry && unauthorized)
      location.replace("/login?next=" + encodeURIComponent(pathname));
  }, [isEntry, unauthorized, pathname]);
  useEffect(() => {
    let prefix = 0;
    function shortcut(e: KeyboardEvent) {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCreating(false);
        setOpen((v) => !v);
        return;
      }
      if (e.key === "Escape") setMobile(false);
      if (
        e.target instanceof HTMLElement &&
        e.target.closest("input,textarea,select,[contenteditable]")
      )
        return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (e.key === "/") {
        e.preventDefault();
        setCreating(false);
        setOpen(true);
      }
      if (
        user &&
        !user.enrollment_required &&
        e.key === "p" &&
        Date.now() - prefix < 900
      )
        location.assign("/");
      prefix = e.key === "g" ? Date.now() : 0;
    }
    window.addEventListener("keydown", shortcut);
    return () => {
      window.removeEventListener("keydown", shortcut);
    };
  }, [user]);
  const resourcePath = pathname.slice(1).split("/-/")[0];
  const { data: resource } = useQuery<Models["Project"] | Models["Group"]>({
    queryKey: ["resource", resourcePath],
    queryFn: skipToken,
  });
  const project = resource && "visibility" in resource ? resource : undefined;
  const projectLinks = project
    ? [
        {
          label: "Project overview",
          href: "/" + project.full_path,
          icon: FolderGit2,
        },
        ...(project.access_level >= 20 || project.visibility === "internal"
          ? [
              {
                label: "Code repository",
                href: link(project, "tree", project.default_branch),
                icon: BookOpen,
              },
            ]
          : []),
        {
          label: "Project members",
          href: link(project, "settings", "members"),
          icon: Users,
        },
        ...(project.access_level >= 40
          ? [
              {
                label: "Repository settings",
                href: link(project, "settings", "repository"),
                icon: ShieldCheck,
              },
            ]
          : []),
        ...(project.access_level === 50
          ? [
              {
                label: "Project settings",
                href: link(project, "settings", "general"),
                icon: Settings,
              },
              {
                label: "Project tokens",
                href: link(project, "settings", "access_tokens"),
                icon: Ticket,
              },
            ]
          : []),
      ]
    : [];
  const availableLinks = user
    ? [
        ...projectLinks,
        { href: "/", label: "Projects", icon: Folders },
        { href: "/explore", label: "Groups", icon: Users },
        { href: "/-/profile/security", label: "Security", icon: ShieldCheck },
        { href: "/-/profile/tokens", label: "Access tokens", icon: Ticket },
        { href: "/-/profile/ssh-keys", label: "SSH keys", icon: KeyRound },
        { href: "/-/profile/gpg-keys", label: "GPG keys", icon: Fingerprint },
        { href: "/-/profile/sessions", label: "Sessions", icon: Laptop },
        ...(user.is_admin
          ? [
              {
                href: "/-/admin/users",
                label: "Admin · Users",
                icon: UserPlus,
              },
              {
                href: "/-/admin/settings",
                label: "Admin · Settings",
                icon: Settings,
              },
              {
                href: "/-/admin/audit",
                label: "Audit events",
                icon: ScrollText,
              },
            ]
          : []),
      ]
    : [{ href: "/login", label: "Sign in", icon: LogIn }];
  const links =
    !impersonating && user?.enrollment_required
      ? availableLinks.filter((link) => link.href === "/-/profile/security")
      : availableLinks;
  const createLinks =
    impersonating || user?.enrollment_required
      ? []
      : [
          { href: "/groups/new", label: "New group", icon: Plus },
          { href: "/projects/new", label: "New project", icon: Plus },
        ];
  const commands = user
    ? creating
      ? createLinks
      : [...links, ...createLinks]
    : links;
  function signOut() {
    setFailed(false);
    void complete(api.POST("/api/v1/auth/logout"))
      .then(() => {
        location.replace("/login");
      })
      .catch(() => {
        setFailed(true);
      });
  }
  const nav = (collapsed: boolean) => (
    <nav aria-label="Account" className="grid gap-1">
      {user && (
        <div className="mb-3 flex items-center gap-2 border-b border-line pb-4">
          <span className="grid size-9 shrink-0 place-items-center rounded-full bg-indigo-100 font-semibold text-indigo-900 dark:bg-indigo-400/20 dark:text-indigo-200">
            {user.username.slice(0, 1).toUpperCase()}
          </span>
          {!collapsed && (
            <div className="grid min-w-0">
              <strong className="truncate font-semibold">{user.name}</strong>
              <span className="truncate text-xs text-muted">
                @{user.username}
              </span>
            </div>
          )}
        </div>
      )}
      {links.map(({ href, label, icon: Icon }) => (
        <Link
          key={href}
          href={href}
          onClick={() => {
            setMobile(false);
          }}
          title={label}
          aria-label={label}
          aria-current={href === pathname ? "page" : undefined}
          className={cn(
            "flex min-h-10 items-center gap-3 rounded-lg px-3 font-medium",
            project && href === "/" && "mt-3 border-t border-line",
            href === pathname
              ? "bg-indigo-50 text-accent dark:bg-indigo-400/10"
              : "text-muted hover:bg-zinc-100 dark:hover:bg-zinc-800",
          )}
        >
          <Icon size={16} />
          {!collapsed && label}
        </Link>
      ))}
      {user && (
        <Button
          variant="ghost"
          className="mt-4 justify-start gap-3 px-3 text-muted"
          aria-label="Sign out"
          title="Sign out"
          onClick={signOut}
        >
          <LogOut />
          {!collapsed && "Sign out"}
        </Button>
      )}
      {failed && !impersonating && <Alert>Sign out failed. Try again.</Alert>}
    </nav>
  );
  return (
    <div className="flex min-h-dvh flex-col">
      <a href="#main" className="sr-only focus:not-sr-only">
        Skip to content
      </a>
      {user && impersonating && (
        <section
          aria-label="Impersonation"
          className="sticky top-0 z-20 flex flex-wrap items-center justify-between gap-3 border-b border-amber-500 bg-amber-100 px-4 py-3 text-amber-950 shadow-sm dark:bg-amber-950 dark:text-amber-100"
        >
          <div className="grid min-w-0 gap-1 wrap-anywhere">
            <strong>Read-only session · Impersonating @{user.username}</strong>
            <span className="text-xs">
              Administrator #{user.impersonator_id} · Sign in again after ending
              this session.
            </span>
          </div>
          <Button
            variant="outline"
            className="bg-transparent"
            onClick={signOut}
          >
            <LogOut />
            Sign out and end impersonation
          </Button>
          {failed && <Alert>Sign out failed. Try again.</Alert>}
        </section>
      )}
      <header className="flex h-16 items-center gap-2 border-b border-line bg-panel px-3 sm:gap-3 sm:px-4">
        <Button
          variant="ghost"
          size="icon"
          className="hidden md:flex"
          aria-expanded={!compact}
          aria-label="Toggle sidebar"
          onClick={() => {
            setCompact(!compact);
          }}
        >
          <PanelLeft />
        </Button>
        {user && (
          <Button
            variant="ghost"
            size="icon"
            className="md:hidden"
            aria-label="Toggle navigation"
            aria-expanded={mobile}
            onClick={() => {
              setMobile(!mobile);
            }}
          >
            {mobile ? <X /> : <Menu />}
          </Button>
        )}
        <Link
          href={user?.enrollment_required ? "/-/profile/security" : "/"}
          className="flex items-center gap-2 text-lg font-bold tracking-tight"
        >
          <span className="rounded-lg bg-indigo-600 p-1.5 text-white">
            <GitBranch size={19} />
          </span>
          BiGit
        </Link>
        <Button
          variant="outline"
          aria-label="Open command palette"
          className="ml-auto px-3 text-muted"
          onClick={() => {
            setCreating(false);
            setOpen(true);
          }}
        >
          <Search />
          <span className="hidden sm:inline">Commands</span>
          <kbd className="font-mono text-xs">⌘ K</kbd>
        </Button>
        {user && !impersonating && !user.enrollment_required && (
          <Button
            size="icon"
            variant="ghost"
            aria-label="Create new"
            title="Create new"
            onClick={() => {
              setCreating(true);
              setOpen(true);
            }}
          >
            <Plus />
          </Button>
        )}
        <Button
          size="icon"
          variant="ghost"
          aria-label="Toggle theme"
          onClick={() => {
            setTheme(resolvedTheme === "dark" ? "light" : "dark");
          }}
        >
          <Sun className="hidden dark:block" />
          <Moon className="dark:hidden" />
        </Button>
      </header>
      {mobile && (
        <div className="border-b border-line bg-panel p-4 md:hidden">
          {nav(false)}
        </div>
      )}
      <div className="flex flex-1">
        <aside
          className={cn(
            "hidden shrink-0 border-r border-line bg-panel p-3 md:block",
            compact ? "w-16" : "w-56",
          )}
        >
          {nav(compact)}
        </aside>
        <main
          id="main"
          className={cn(
            "min-w-0 flex-1 p-4 sm:p-8 lg:p-10",
            isEntry && "canvas flex items-center justify-center",
          )}
        >
          {isEntry ? (
            children
          ) : (
            <div className="mx-auto max-w-7xl">
              {user && !needsEnrollment ? (
                <ReadOnlySession.Provider value={impersonating}>
                  {children}
                </ReadOnlySession.Provider>
              ) : account.error && !unauthorized ? (
                <Retry error={account.error} refetch={account.refetch} />
              ) : (
                <Skeleton />
              )}
            </div>
          )}
        </main>
      </div>
      <Command.Dialog
        open={open}
        onOpenChange={setOpen}
        label={creating ? "Create new" : "Commands"}
        title={creating ? "Create new" : "Commands"}
        overlayClassName="fixed inset-0 bg-black/40"
        contentClassName="fixed inset-x-4 top-[15%] mx-auto max-w-md overflow-hidden rounded-xl border border-line bg-panel shadow-xl"
      >
        <Command.Input
          autoFocus
          aria-label="Filter commands"
          placeholder={
            creating ? "What do you want to create?" : "Search commands"
          }
          className="w-full border-b border-line p-4 focus-visible:-outline-offset-2"
        />
        <Command.List className="max-h-[60dvh] overflow-auto p-2 [&_[cmdk-item]]:flex [&_[cmdk-item]]:cursor-pointer [&_[cmdk-item]]:items-center [&_[cmdk-item]]:gap-3 [&_[cmdk-item]]:rounded-md [&_[cmdk-item]]:p-3 [&_[data-selected=true]]:bg-indigo-50 dark:[&_[data-selected=true]]:bg-zinc-800">
          <Command.Empty className="p-3 text-muted">
            No matching commands
          </Command.Empty>
          {commands.map(({ label, href, icon: Icon }) => (
            <Command.Item
              key={href}
              onSelect={() => {
                location.assign(href);
              }}
            >
              <Icon size={16} />
              {label}
            </Command.Item>
          ))}
          {!creating &&
            (["light", "dark", "system"] as const).map((theme, i) => {
              const Icon = [Sun, Moon, Monitor][i];
              return (
                <Command.Item
                  key={theme}
                  onSelect={() => {
                    setTheme(theme);
                    setOpen(false);
                  }}
                >
                  <Icon size={16} />
                  Use {theme} theme
                </Command.Item>
              );
            })}
        </Command.List>
      </Command.Dialog>
    </div>
  );
}
