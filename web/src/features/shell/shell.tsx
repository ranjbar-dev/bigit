"use client";
import { UserAvatar } from "@/features/shared/avatar";
import { contentCreateLinks } from "@/features/content/routes";
import { useState, useEffect, useRef, type ReactNode } from "react";
import { Command } from "cmdk";
import * as Dialog from "@radix-ui/react-dialog";
import {
  LogOut,
  Moon,
  PanelLeft,
  Search,
  Sun,
  Monitor,
  Plus,
  Menu,
  X,
  ListTodo,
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
import { buildNav, navLinks, type NavLink } from "./nav";
import { Sidebar } from "./sidebar";
import { api, complete, read, ApiFailure, type Models } from "@/lib/api/client";
import { useLiveUpdates } from "@/features/shared/events";
import { LiveUpdates } from "@/features/live/live";
import { useAccount } from "@/features/auth/account";
import { Logo } from "@/components/brand/logo";
import { isPublicEntry } from "@/lib/public-entry";
import { Alert, Retry, ReadOnlySession } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { RouteFade } from "@/components/ui/route-fade";
import { cn } from "@/lib/utils";
import { useFormat } from "@/features/shared/format";
import { keys } from "@/features/issues/queries";
import { mrKeys } from "@/features/merge_requests/api";
import Link from "next/link";
import { toast } from "sonner";
import { Toaster } from "@/components/ui/sonner";
import * as feA from "@/features/search/navigation";
import { UserMenu } from "@/features/profile/user-menu";
import { peopleKeys, profileUsername } from "@/features/people/model";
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

function Workspace({ children }: { children: ReactNode }) {
  const pathname = usePathname();
  const isEntry = isPublicEntry(pathname);
  // The AI chat with its site preview uses the whole window.
  const isWide = /\/-\/ai\/chat(\/\d+)?$/.test(pathname);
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
  // While the account is loading, the header keeps the signed-in layout's
  // slots (empty), so its controls do not move when it arrives.
  const reserving = !user && !isEntry && account.isPending;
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
  const username = profileUsername(pathname);
  const { data: person } = useQuery<Models["UserProfile"]>({
    queryKey: peopleKeys.profile(username ?? ""),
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
  const model = buildNav({
    pathname,
    user,
    project,
    group,
    person: username ? person : undefined,
    issuesHidden,
    mrsHidden: !canReadMrs || mrsHidden,
    aiEnabled: !!aiSettings.data?.enabled,
    issueCount:
      issueCount.data === undefined
        ? undefined
        : format.number(issueCount.data.opened),
    mrCount:
      mrCount.data === undefined
        ? undefined
        : format.number(mrCount.data.opened),
  });
  const links = navLinks(model).map(({ href, label, icon, command }) => ({
    href,
    label: command ?? label,
    icon,
  }));
  const settingsLinks =
    user && (impersonating || !user.enrollment_required)
      ? profileLinks(user).map(({ href, label, icon }) => ({
          href,
          label: "User settings · " + label,
          icon,
        }))
      : [];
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
          ...(user?.is_admin
            ? [{ href: "/-/admin/users/new", label: "New user", icon: Plus }]
            : []),
        ];
  const helpLinks: NavLink[] = [
    { href: "/-/help", label: "Help", icon: CircleHelp },
  ];
  // Every destination once (the user settings pages are also in the sidebar
  // on their own pages).
  const commands = (
    user
      ? creating
        ? createLinks
        : [...links, ...settingsLinks, ...createLinks, ...helpLinks]
      : links
  ).filter(
    (item, index, all) =>
      all.findIndex((other) => other.href === item.href) === index,
  );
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
  const nav = (collapsed: boolean) => (
    <Sidebar
      model={model}
      pathname={pathname}
      iconOnly={collapsed}
      onNavigate={() => {
        setMobile(false);
      }}
    />
  );
  const bars = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const node = bars.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      document.documentElement.style.setProperty(
        "--shell-top",
        String(node.offsetHeight) + "px",
      );
    });
    observer.observe(node);
    return () => {
      observer.disconnect();
    };
  }, []);
  return (
    <div className="flex min-h-dvh flex-col">
      <a
        href="#main"
        className="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-[60] focus:rounded-lg focus:border focus:border-line focus:bg-panel focus:px-4 focus:py-2 focus:font-medium focus:shadow-lg"
      >
        Skip to content
      </a>
      {/* The shell stays while the page scrolls: the bars stick to the top
          and the sidebar below them (`--shell-top` is the bars' height). */}
      <div ref={bars} className="sticky top-0 z-20">
        {user && impersonating && (
          <section
            aria-label="Impersonation"
            className="flex flex-wrap items-center justify-between gap-3 border-b border-amber-500 bg-amber-100 px-4 py-3 text-amber-950 shadow-sm dark:bg-amber-950 dark:text-amber-100"
          >
            <div className="grid min-w-0 gap-1 wrap-anywhere">
              <strong className="inline-flex flex-wrap items-center gap-2">
                <UserAvatar user={user} size={24} />
                Read-only session · Impersonating @{user.username}
              </strong>
              <span className="text-xs">
                Administrator #{user.impersonator_id} · Sign in again after
                ending this session.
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
        <header className="shell-header flex h-16 items-center gap-2 border-b border-line bg-panel px-3 sm:gap-3 sm:px-4">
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
          {reserving && (
            <span aria-hidden className="size-10 shrink-0 md:hidden" />
          )}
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
            className="flex items-center"
          >
            <Logo variant="lockup" />
          </Link>
          {user && <feA.HeaderSearch project={project} group={group} />}
          {reserving && (
            <span
              aria-hidden
              className="hidden w-64 md:ml-auto md:block lg:w-80"
            />
          )}
          <Button
            variant="outline"
            // Named by its content, "Commands: open command palette", which
            // starts with the visible text (WCAG 2.5.3 label in name); the key
            // hint is announced through aria-keyshortcuts.
            aria-keyshortcuts="Control+K Meta+K"
            className={cn(
              "ml-auto px-3 text-muted",
              (user || reserving) && "md:ml-0",
            )}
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
                title="To-Do List"
                aria-current={
                  pathname === "/dashboard/todos" ? "page" : undefined
                }
              >
                <ListTodo aria-hidden />
                {/* Named by its text: the visible count is part of the name. */}
                <span className="sr-only">To-Do List</span>
                {!!todoCount.data?.pending && (
                  <span className="absolute -top-0.5 -right-0.5 min-w-4 rounded-full bg-indigo-600 px-1 text-center text-[10px] leading-4 font-semibold text-white">
                    {todoCount.data.pending > 99
                      ? "99+"
                      : format.number(todoCount.data.pending)}
                    <span className="sr-only"> pending</span>
                  </span>
                )}
              </Link>
            </Button>
          )}
          {reserving && (
            <>
              <span aria-hidden className="size-10 shrink-0" />
              <span aria-hidden className="size-10 shrink-0" />
            </>
          )}
          <Button
            size="icon"
            variant="ghost"
            aria-label="Toggle theme"
            className={cn((user || reserving) && "hidden sm:flex")}
            onClick={() => {
              chooseTheme(resolvedTheme === "dark" ? "light" : "dark");
            }}
          >
            <Sun className="hidden dark:block" />
            <Moon className="dark:hidden" />
          </Button>
          {reserving && <span aria-hidden className="size-10 shrink-0" />}
          {user && (
            <UserMenu user={user} onSignOut={signOut} onShortcuts={openHelp} />
          )}
        </header>
      </div>
      <div className="flex flex-1">
        <aside
          className={cn(
            "shell-sidebar sticky top-(--shell-top) hidden h-[calc(100dvh-var(--shell-top))] shrink-0 self-start overflow-y-auto border-r border-line bg-panel p-2 md:block",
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
            "min-w-0 flex-1",
            !isWide && "p-4 sm:p-8 lg:p-10",
            isEntry && "canvas flex items-center justify-center",
          )}
        >
          {isEntry ? (
            <Streamed>{children}</Streamed>
          ) : (
            <div className={cn(!isWide && "mx-auto max-w-7xl")}>
              {/* In the flow, above the page: its notice never covers a control. */}
              <LiveUpdates
                user={
                  user && !impersonating && !user.enrollment_required
                    ? user
                    : undefined
                }
                resource={
                  project
                    ? { kind: "project", id: project.id }
                    : group
                      ? { kind: "group", id: group.id }
                      : undefined
                }
              />
              <RouteFade>
                {user && !needsEnrollment ? (
                  <ReadOnlySession.Provider value={impersonating}>
                    {children}
                  </ReadOnlySession.Provider>
                ) : account.error && !unauthorized ? (
                  <Retry error={account.error} refetch={account.refetch} />
                ) : (
                  <Loading variant="page" />
                )}
              </RouteFade>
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
