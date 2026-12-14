"use client";
import {
  CONTENT_SECTIONS,
  contentCreateLinks,
  contentLinks,
  groupContentLinks,
} from "@/features/content/routes";
import { useState, useEffect, useRef, type ReactNode } from "react";
import { Command } from "cmdk";
import * as Dialog from "@radix-ui/react-dialog";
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
  Ticket,
  Folders,
  UserPlus,
  Settings,
  ScrollText,
  Plus,
  Menu,
  X,
  CircleDot,
  Milestone,
  Tag,
  ListTodo,
  GitMerge,
  Rocket,
  CalendarClock,
  FileCode2,
  Server,
  Variable,
  Sparkles,
  CircleHelp,
  Keyboard,
} from "lucide-react";
import {
  QueryClient,
  QueryClientProvider,
  useQuery,
  useQueryClient,
  skipToken,
} from "@tanstack/react-query";
import { useTheme } from "next-themes";
import { usePathname } from "next/navigation";
import { Button } from "@/components/ui/button";
import { link } from "@/features/repository/model";
import { api, complete, read, ApiFailure, type Models } from "@/lib/api/client";
import { useLiveUpdates } from "@/features/shared/events";
import { useAccount } from "@/features/auth/account";
import { isPublicEntry } from "@/lib/public-entry";
import {
  Alert,
  Retry,
  Skeleton,
  ReadOnlySession,
} from "@/features/shared/form";
import { cn } from "@/lib/utils";
import { useFormat } from "@/features/shared/format";
import { keys } from "@/features/issues/queries";
import { mrKeys } from "@/features/merge_requests/api";
import Link from "next/link";
import { toast } from "sonner";
import { Toaster } from "@/components/ui/sonner";
import * as feA from "@/features/search/navigation";
import { UserMenu } from "@/features/profile/user-menu";
import { profileLinks } from "@/features/profile/links";
import {
  ShortcutsProvider,
  useShortcutsHelp,
} from "@/features/shortcuts/provider";
import { useNavigationShortcuts } from "@/features/shortcuts/pages";
import { useAiSettings } from "@/features/ai/api";
import {
  ThemeSync,
  usePersistTheme,
  type Theme,
} from "@/features/profile/theme";

export function Shell({ children }: { children: ReactNode }) {
  const [client] = useState(
    () =>
      new QueryClient({
        defaultOptions: { queries: { retry: false, staleTime: 10000 } },
      }),
  );
  return (
    <QueryClientProvider client={client}>
      <ShortcutsProvider>
        <Workspace>{children}</Workspace>
      </ShortcutsProvider>
    </QueryClientProvider>
  );
}

/**
 * Renders server-streamed page content below a component instead of directly
 * below a host element. While the page's RSC rows are still streaming, React
 * suspends on them during hydration and replays the parent fiber; replaying a
 * host element (here `<main>`) claims its DOM node a second time with the
 * hydration cursor already inside it, which fails hydration (React #418)
 * whenever the stream is slower than the JavaScript. Replaying a component
 * claims no DOM, so the retry resumes at the right node.
 */
function Streamed({ children }: { children: ReactNode }) {
  return children;
}

type NavLink = {
  href: string;
  label: string;
  icon: typeof Users;
  count?: string;
};

function Workspace({ children }: { children: ReactNode }) {
  const pathname = usePathname();
  const isEntry = isPublicEntry(pathname);
  const account = useAccount(!isEntry);
  const user = isEntry ? undefined : account.data;
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [creating, setCreating] = useState(false);
  const [compact, setCompact] = useState(false);
  const [mobile, setMobile] = useState(false);
  const [failed, setFailed] = useState(false);
  // The palette opens from a button, Ctrl/⌘ K or a shortcut and has no Radix
  // trigger, so Radix cannot return focus on close: remember where focus was
  // outside the palette and go back there.
  const opener = useRef<HTMLElement | null>(null);
  useEffect(() => {
    function remember(event: FocusEvent) {
      const target = event.target;
      if (target instanceof HTMLElement && !target.closest("[cmdk-dialog]"))
        opener.current = target;
    }
    document.addEventListener("focusin", remember);
    return () => {
      document.removeEventListener("focusin", remember);
    };
  }, []);
  useEffect(() => {
    if (open) return;
    const timer = window.setTimeout(() => {
      const target = opener.current;
      if (
        target?.isConnected &&
        (document.activeElement === document.body || !document.activeElement)
      )
        target.focus();
    });
    return () => {
      window.clearTimeout(timer);
    };
  }, [open]);
  const { resolvedTheme } = useTheme();
  const persistTheme = usePersistTheme();
  function chooseTheme(theme: Theme) {
    void persistTheme(theme).catch(() => {
      toast.error("Your theme couldn’t be saved to your profile.");
    });
  }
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
  const resourcePath = pathname.slice(1).split("/-/")[0];
  const { data: resource } = useQuery<Models["Project"] | Models["Group"]>({
    queryKey: ["resource", resourcePath],
    queryFn: skipToken,
  });
  useEffect(() => {
    // Ctrl/⌘ K works everywhere, even while typing; the other shortcuts
    // live in the shortcuts registry (features/shortcuts).
    function shortcut(e: KeyboardEvent) {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCreating(false);
        setOpen((v) => !v);
      }
    }
    window.addEventListener("keydown", shortcut);
    return () => {
      window.removeEventListener("keydown", shortcut);
    };
  }, []);
  const openHelp = useShortcutsHelp();
  const project = resource && "visibility" in resource ? resource : undefined;
  const group = resource && !("visibility" in resource) ? resource : undefined;
  const format = useFormat();
  const queryClient = useQueryClient();
  // One cheap count request per project, shared with the issue list's totals.
  const issueCount = useQuery({
    queryKey: keys.statistics(project?.id ?? 0, {}),
    enabled: !!project && !!user,
    queryFn: async () => {
      const { response, data } = await api.GET(
        "/api/v1/projects/{id}/issues_statistics",
        { params: { path: { id: String(project?.id) }, query: {} } },
      );
      if (!response.ok || !data) throw new ApiFailure(response.status);
      return data;
    },
  });
  const canReadMrs =
    !!project &&
    (project.access_level >= 20 || project.visibility === "internal");
  const mrCount = useQuery({
    queryKey: mrKeys.statistics(project?.id ?? 0, {}),
    enabled: canReadMrs && !!user,
    queryFn: async () => {
      const { response, data } = await api.GET(
        "/api/v1/projects/{id}/merge_requests_statistics",
        { params: { path: { id: String(project?.id) }, query: {} } },
      );
      if (!response.ok || !data) throw new ApiFailure(response.status);
      return data;
    },
  });
  const mrsHidden =
    mrCount.error instanceof ApiFailure && mrCount.error.status === 404;
  const todoCount = useQuery({
    queryKey: ["todos", "count"],
    enabled: !!user && !impersonating && !user.enrollment_required,
    staleTime: 30000,
    queryFn: () => read(api.GET("/api/v1/todos/count")),
  });
  useLiveUpdates(
    user && !impersonating && !user.enrollment_required ? ["todos"] : [],
    () => {
      void queryClient.invalidateQueries({ queryKey: ["todos"] });
    },
  );
  const issuesHidden =
    issueCount.error instanceof ApiFailure && issueCount.error.status === 404;
  const aiSettings = useAiSettings(
    project ?? { id: 0, access_level: 0, archived: false },
    !!project && !!user,
  );
  const navigable = !!user && (impersonating || !user.enrollment_required);
  useNavigationShortcuts({
    signedIn: navigable,
    openSearch: () => {
      setCreating(false);
      setOpen(true);
    },
    project: project && {
      full_path: project.full_path,
      default_branch: project.default_branch,
      issues: !issuesHidden,
      mergeRequests: canReadMrs && !mrsHidden,
      repository: canReadMrs,
    },
    group,
  });
  const projectLinks: NavLink[] = project
    ? [
        {
          label: "Project overview",
          href: "/" + project.full_path,
          icon: FolderGit2,
        },
        {
          label: "Project members",
          href: link(project, "settings", "members"),
          icon: Users,
        },
        {
          label: "Labels",
          href: link(project, "labels"),
          icon: Tag,
        },
        ...(issuesHidden
          ? []
          : [
              {
                label: "Issues",
                href: link(project, "issues"),
                icon: CircleDot,
                count:
                  issueCount.data === undefined
                    ? undefined
                    : format.number(issueCount.data.opened),
              },
              {
                label: "Milestones",
                href: link(project, "milestones"),
                icon: Milestone,
              },
            ]),
        ...contentLinks(project, "plan"),
        ...(canReadMrs
          ? [
              ...(mrsHidden
                ? []
                : [
                    {
                      label: "Merge requests",
                      href: link(project, "merge_requests"),
                      icon: GitMerge,
                      count:
                        mrCount.data === undefined
                          ? undefined
                          : format.number(mrCount.data.opened),
                    },
                  ]),
              {
                label: "Code repository",
                href: link(project, "tree", project.default_branch),
                icon: BookOpen,
              },
              {
                label: "Pipelines",
                href: link(project, "pipelines"),
                icon: Rocket,
              },
              ...contentLinks(project, "code"),
              ...contentLinks(project, "deploy"),
            ]
          : []),
        ...(project.access_level >= 20 && aiSettings.data?.enabled
          ? [
              {
                label: "AI tasks",
                href: link(project, "ai", "tasks"),
                icon: Sparkles,
              },
            ]
          : []),
        ...(project.access_level >= 30 && !project.archived
          ? [
              {
                label: "Pipeline editor",
                href: link(project, "ci", "editor"),
                icon: FileCode2,
              },
              {
                label: "Pipeline schedules",
                href: link(project, "pipeline_schedules"),
                icon: CalendarClock,
              },
            ]
          : []),
        ...feA.deployLinks(project),
        ...(project.access_level >= 40
          ? [
              {
                label: "Repository settings",
                href: link(project, "settings", "repository"),
                icon: ShieldCheck,
              },
              {
                label: "Merge request settings",
                href: link(project, "settings", "merge_requests"),
                icon: GitMerge,
              },
              {
                label: "CI/CD settings",
                href: link(project, "settings", "ci_cd"),
                icon: Settings,
              },
              {
                label: "AI settings",
                href: link(project, "settings", "ai"),
                icon: Sparkles,
              },
              ...contentLinks(project, "settings"),
            ]
          : []),
        ...feA.projectSettingsLinks(project),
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
    : group
      ? [
          { label: "Group overview", href: "/" + group.full_path, icon: Users },
          {
            label: "Group members",
            href: "/" + group.full_path + "/-/settings/members",
            icon: Users,
          },
          {
            label: "Issues",
            href: "/" + group.full_path + "/-/issues",
            icon: CircleDot,
          },
          {
            label: "Merge requests",
            href: "/" + group.full_path + "/-/merge_requests",
            icon: GitMerge,
          },
          {
            label: "Labels",
            href: "/" + group.full_path + "/-/labels",
            icon: Tag,
          },
          {
            label: "Milestones",
            href: "/" + group.full_path + "/-/milestones",
            icon: Milestone,
          },
          ...groupContentLinks(group),
          ...(group.access_level >= 40
            ? [
                {
                  label: "CI/CD settings",
                  href: "/" + group.full_path + "/-/settings/ci_cd",
                  icon: Settings,
                },
              ]
            : []),
          ...feA.groupLinks(group),
        ]
      : [];
  const availableLinks: NavLink[] = user
    ? [
        ...projectLinks,
        { href: "/", label: "Projects", icon: Folders },
        { href: "/explore", label: "Groups", icon: Users },
        { href: "/dashboard/todos", label: "To-Do List", icon: ListTodo },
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
              {
                href: "/-/admin/runners",
                label: "Admin · Runners",
                icon: Server,
              },
              {
                href: "/-/admin/ci_cd",
                label: "Admin · CI/CD variables",
                icon: Variable,
              },
              {
                href: "/-/admin/ai",
                label: "Admin · AI",
                icon: Sparkles,
              },
              ...feA.adminLinks,
            ]
          : []),
      ]
    : [{ href: "/login", label: "Sign in", icon: LogIn }];
  const settingsLinks =
    user && (impersonating || !user.enrollment_required)
      ? profileLinks(user).map(({ href, label, icon }) => ({
          href,
          label: "User settings · " + label,
          icon,
        }))
      : [];
  const links: NavLink[] =
    !impersonating && user?.enrollment_required
      ? [{ href: "/-/profile/security", label: "Security", icon: ShieldCheck }]
      : availableLinks;
  const createLinks =
    impersonating || user?.enrollment_required
      ? []
      : [
          ...(project && !project.archived && !issuesHidden
            ? [
                {
                  href: link(project, "issues", "new"),
                  label: "New issue",
                  icon: Plus,
                },
              ]
            : []),
          ...(project && !project.archived && project.access_level >= 30
            ? [
                {
                  href: link(project, "merge_requests", "new"),
                  label: "New merge request",
                  icon: Plus,
                },
              ]
            : []),
          ...contentCreateLinks(project ?? undefined),
          { href: "/groups/new", label: "New group", icon: Plus },
          { href: "/projects/new", label: "New project", icon: Plus },
        ];
  const helpLinks: NavLink[] = [
    { href: "/-/help", label: "Help", icon: CircleHelp },
  ];
  const commands = user
    ? creating
      ? createLinks
      : [...links, ...settingsLinks, ...createLinks, ...helpLinks]
    : links;
  function signOut() {
    setFailed(false);
    void complete(api.POST("/api/v1/auth/logout"))
      .then(() => {
        location.replace("/login");
      })
      .catch(() => {
        setFailed(true);
        if (!impersonating) toast.error("Sign out failed. Try again.");
      });
  }
  const active = (href: string) =>
    href === pathname ||
    (/\/-\/(issues|milestones|labels|merge_requests|pipelines|pipeline_schedules|container_registry|packages|settings\/webhooks)$/.test(
      href,
    ) &&
      pathname.startsWith(href + "/")) ||
    (CONTENT_SECTIONS.test(href) && pathname.startsWith(href + "/"));
  const nav = (collapsed: boolean) => (
    <nav aria-label="Main" className="grid gap-1">
      {links.map(({ href, label, icon: Icon, count }) => (
        <Link
          key={href}
          href={href}
          onClick={() => {
            setMobile(false);
          }}
          title={label}
          // Expanded, the name comes from the visible text (WCAG 2.5.3 label
          // in name), "Issues 3 open"; collapsed to icons, from the label.
          aria-label={
            collapsed
              ? count === undefined
                ? label
                : label + " " + count + " open"
              : undefined
          }
          aria-current={active(href) ? "page" : undefined}
          className={cn(
            "flex min-h-10 items-center gap-3 rounded-lg px-3 font-medium",
            (project || group) && href === "/" && "mt-3 border-t border-line",
            active(href)
              ? "bg-indigo-50 text-accent dark:bg-indigo-400/10"
              : "text-muted hover:bg-zinc-100 dark:hover:bg-zinc-800",
          )}
        >
          <Icon size={16} />
          {!collapsed && (
            <span className="min-w-0 flex-1 truncate">{label}</span>
          )}
          {!collapsed && count !== undefined && (
            <span className="rounded-full bg-zinc-100 px-2 text-xs text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300">
              {count}
              <span className="sr-only"> open</span>
            </span>
          )}
        </Link>
      ))}
    </nav>
  );
  return (
    <div className="flex min-h-dvh flex-col">
      <a
        href="#main"
        className="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-[60] focus:rounded-lg focus:border focus:border-line focus:bg-panel focus:px-4 focus:py-2 focus:font-medium focus:shadow-lg"
      >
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
          // Narrow screens: the sidebar opens as a drawer (a modal dialog, so
          // focus stays inside, Escape closes it and focus returns here).
          <Dialog.Root open={mobile} onOpenChange={setMobile}>
            <Dialog.Trigger asChild>
              <Button
                variant="ghost"
                size="icon"
                className="md:hidden"
                aria-label="Open navigation"
              >
                <Menu />
              </Button>
            </Dialog.Trigger>
            <Dialog.Portal>
              <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40 md:hidden" />
              <Dialog.Content
                aria-describedby={undefined}
                className="fixed inset-y-0 left-0 z-50 flex w-72 max-w-[85vw] flex-col gap-3 overflow-y-auto border-r border-line bg-panel p-3 shadow-xl md:hidden"
              >
                <div className="flex items-center justify-between gap-2 pl-3">
                  <Dialog.Title className="font-semibold">
                    Navigation
                  </Dialog.Title>
                  <Dialog.Close asChild>
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label="Close navigation"
                    >
                      <X />
                    </Button>
                  </Dialog.Close>
                </div>
                {nav(false)}
              </Dialog.Content>
            </Dialog.Portal>
          </Dialog.Root>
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
        {user && <feA.HeaderSearch project={project} group={group} />}
        <Button
          variant="outline"
          // Named by its content, "Commands: open command palette", which
          // starts with the visible text (WCAG 2.5.3 label in name); the key
          // hint is announced through aria-keyshortcuts.
          aria-keyshortcuts="Control+K Meta+K"
          className={cn("ml-auto px-3 text-muted", user && "md:ml-0")}
          onClick={() => {
            setCreating(false);
            setOpen(true);
          }}
        >
          <Search />
          <span className="sr-only sm:not-sr-only">Commands</span>
          <span className="sr-only">: open command palette</span>
          <kbd aria-hidden className="hidden font-mono text-xs sm:inline">
            ⌘ K
          </kbd>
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
        {user && !impersonating && !user.enrollment_required && (
          <Button asChild size="icon" variant="ghost">
            <Link
              href="/dashboard/todos"
              className="relative"
              aria-label={
                todoCount.data?.pending
                  ? "To-Do List (" +
                    format.number(todoCount.data.pending) +
                    " pending)"
                  : "To-Do List"
              }
              title="To-Do List"
              aria-current={
                pathname === "/dashboard/todos" ? "page" : undefined
              }
            >
              <ListTodo />
              {!!todoCount.data?.pending && (
                <span
                  aria-hidden
                  className="absolute -top-0.5 -right-0.5 min-w-4 rounded-full bg-indigo-600 px-1 text-center text-[10px] leading-4 font-semibold text-white"
                >
                  {todoCount.data.pending > 99
                    ? "99+"
                    : format.number(todoCount.data.pending)}
                </span>
              )}
            </Link>
          </Button>
        )}
        <Button
          size="icon"
          variant="ghost"
          aria-label="Toggle theme"
          className={cn(user && "hidden sm:flex")}
          onClick={() => {
            chooseTheme(resolvedTheme === "dark" ? "light" : "dark");
          }}
        >
          <Sun className="hidden dark:block" />
          <Moon className="dark:hidden" />
        </Button>
        {user && (
          <UserMenu user={user} onSignOut={signOut} onShortcuts={openHelp} />
        )}
      </header>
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
          // The skip link's target: focus moves here, then Tab continues
          // inside the content.
          tabIndex={-1}
          className={cn(
            "min-w-0 flex-1 p-4 sm:p-8 lg:p-10",
            isEntry && "canvas flex items-center justify-center",
          )}
        >
          {isEntry ? (
            <Streamed>{children}</Streamed>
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
        onOpenChange={(next) => {
          setOpen(next);
          if (!next) setQuery("");
        }}
        label={creating ? "Create new" : "Commands"}
        title={creating ? "Create new" : "Commands"}
        overlayClassName="fixed inset-0 bg-black/40"
        contentClassName="fixed inset-x-4 top-[15%] mx-auto max-w-md overflow-hidden rounded-xl border border-line bg-panel shadow-xl"
      >
        <Command.Input
          autoFocus
          value={query}
          onValueChange={setQuery}
          aria-label="Filter commands"
          placeholder={
            creating ? "What do you want to create?" : "Search commands"
          }
          className="w-full border-b border-line p-4 focus-visible:-outline-offset-2"
        />
        <Command.List className="max-h-[60dvh] overflow-auto p-2 [&_[cmdk-item]]:flex [&_[cmdk-item]]:cursor-pointer [&_[cmdk-item]]:items-center [&_[cmdk-item]]:gap-3 [&_[cmdk-item]]:rounded-md [&_[cmdk-item]]:p-3 [&_[data-selected=true]]:bg-indigo-50 dark:[&_[data-selected=true]]:bg-zinc-800">
          {(creating || !user || query.trim().length < 2) && (
            <Command.Empty className="p-3 text-muted">
              No matching commands
            </Command.Empty>
          )}
          {!creating && user && open && (
            <feA.PaletteSearch query={query} project={project} group={group} />
          )}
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
          {!creating && openHelp && (
            <Command.Item
              onSelect={() => {
                setOpen(false);
                openHelp();
              }}
            >
              <Keyboard size={16} />
              Keyboard shortcuts
            </Command.Item>
          )}
          {!creating &&
            (["light", "dark", "system"] as const).map((theme, i) => {
              const Icon = [Sun, Moon, Monitor][i];
              return (
                <Command.Item
                  key={theme}
                  onSelect={() => {
                    chooseTheme(theme);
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
      <ThemeSync user={user} />
      <Toaster />
    </div>
  );
}
