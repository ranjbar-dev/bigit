import {
  BookOpen,
  CalendarClock,
  ChartNoAxesColumn,
  CircleDot,
  Code2,
  FileCode2,
  FolderGit2,
  Folders,
  GitBranch,
  GitCommitHorizontal,
  GitCompare,
  GitMerge,
  History,
  KeyRound,
  ListTodo,
  LogIn,
  MessageSquareCode,
  Milestone,
  Package,
  Rocket,
  Scissors,
  ScrollText,
  Send,
  Server,
  Settings,
  ShieldCheck,
  SquareKanban,
  Sparkles,
  Tag,
  Tags,
  Ticket,
  UserPlus,
  UserRound,
  Users,
  Variable,
  Wrench,
  type LucideIcon,
} from "lucide-react";
import type { Models } from "@/lib/api/client";
import { link } from "@/features/repository/model";
import {
  CONTENT_SECTIONS,
  contentLinks,
  groupContentLinks,
} from "@/features/content/routes";
import { profileLinks } from "@/features/profile/links";
import { profileHref, TABS, type Tab } from "@/features/people/model";
import * as feA from "@/features/search/navigation";

/** One sidebar destination. */
export type NavLink = {
  href: string;
  /** Text shown in the sidebar. */
  label: string;
  icon: LucideIcon;
  /** Open-item count shown as a badge. */
  count?: string;
  /**
   * Screen-reader-only text after the label, for a label that repeats
   * another entry's ("Repository" + "settings").
   */
  suffix?: string;
  /** Label in the command palette (defaults to `label`). */
  command?: string;
};

/** A collapsible group of destinations (GitLab's Manage, Plan, Code, …). */
export type NavSection = {
  id: string;
  label: string;
  icon: LucideIcon;
  items: NavLink[];
  /** Sub-pages of the section without a sidebar entry of their own. */
  routes?: RegExp;
};

export type NavContext =
  "project" | "group" | "person" | "admin" | "profile" | "dashboard" | "entry";

/** The sidebar of one context: entries always shown, then the sections. */
export type NavModel = {
  context: NavContext;
  pinned: NavLink[];
  sections: NavSection[];
};

type Project = Models["Project"];
type Group = Models["Group"];
type User = Pick<
  Models["User"],
  "is_admin" | "enrollment_required" | "impersonator_id"
>;

export type NavInput = {
  pathname: string;
  user?: User;
  project?: Project;
  group?: Group;
  /** The person whose profile the page shows. */
  person?: Pick<Models["UserProfile"], "username" | "name">;
  /** Issues are disabled or hidden from the viewer. */
  issuesHidden?: boolean;
  /** Merge requests are disabled or hidden from the viewer. */
  mrsHidden?: boolean;
  /** The project has AI assist enabled. */
  aiEnabled?: boolean;
  issueCount?: string;
  mrCount?: string;
};

const nonEmpty = (sections: NavSection[]) =>
  sections.filter((section) => section.items.length > 0);

/** The repository pages a viewer of the project's code can open. */
function canReadCode(project: Project) {
  return project.access_level >= 20 || project.visibility === "internal";
}

function projectSections(input: NavInput, project: Project): NavSection[] {
  const { issuesHidden, mrsHidden, aiEnabled, issueCount, mrCount } = input;
  const code = canReadCode(project);
  const developer = project.access_level >= 30 && !project.archived;
  const maintainer = project.access_level >= 40;
  const owner = project.access_level === 50;
  const plan = contentLinks(project, "plan");
  const boards = plan.filter((item) => item.label === "Issue boards");
  const others = plan.filter((item) => item.label !== "Issue boards");
  return nonEmpty([
    {
      id: "manage",
      label: "Manage",
      icon: Users,
      items: [
        {
          label: "Members",
          command: "Project members",
          href: link(project, "settings", "members"),
          icon: Users,
        },
        { label: "Labels", href: link(project, "labels"), icon: Tag },
      ],
    },
    {
      id: "plan",
      label: "Plan",
      icon: SquareKanban,
      routes: /^(issues|milestones|boards|wikis)(\/|$)/,
      items: [
        ...(issuesHidden
          ? []
          : [
              {
                label: "Issues",
                href: link(project, "issues"),
                icon: CircleDot,
                count: issueCount,
              },
            ]),
        ...boards,
        ...(issuesHidden
          ? []
          : [
              {
                label: "Milestones",
                href: link(project, "milestones"),
                icon: Milestone,
              },
            ]),
        ...others,
      ],
    },
    {
      id: "code",
      label: "Code",
      icon: Code2,
      routes:
        /^(merge_requests|tree|blob|blame|raw|commits|commit|branches|tags|compare|snippets|edit|new|upload|create_dir)(\/|$)/,
      items: code
        ? [
            ...(mrsHidden
              ? []
              : [
                  {
                    label: "Merge requests",
                    href: link(project, "merge_requests"),
                    icon: GitMerge,
                    count: mrCount,
                  },
                ]),
            {
              label: "Repository",
              command: "Code repository",
              href: link(project, "tree", project.default_branch),
              icon: BookOpen,
            },
            {
              label: "Branches",
              href: link(project, "branches"),
              icon: GitBranch,
            },
            {
              label: "Commits",
              href: link(project, "commits", project.default_branch),
              icon: GitCommitHorizontal,
            },
            { label: "Tags", href: link(project, "tags"), icon: Tags },
            {
              label: "Compare revisions",
              href: link(project, "compare"),
              icon: GitCompare,
            },
            ...contentLinks(project, "code"),
          ]
        : [],
    },
    {
      id: "build",
      label: "Build",
      icon: Rocket,
      routes: /^(pipelines|jobs|pipeline_schedules|ci|ai)(\/|$)/,
      items: [
        ...(code
          ? [
              {
                label: "Pipelines",
                href: link(project, "pipelines"),
                icon: Rocket,
              },
            ]
          : []),
        ...(developer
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
        ...(project.access_level >= 20 && aiEnabled
          ? [
              {
                label: "AI tasks",
                href: link(project, "ai", "tasks"),
                icon: Sparkles,
              },
            ]
          : []),
      ],
    },
    {
      id: "deploy",
      label: "Deploy",
      icon: Package,
      routes: /^(releases|container_registry|packages)(\/|$)/,
      items: [
        ...(code ? contentLinks(project, "deploy") : []),
        ...feA.deployLinks(project),
      ],
    },
    {
      id: "settings",
      label: "Settings",
      icon: Settings,
      routes: /^settings\/(?!members$)/,
      items: [
        ...(maintainer
          ? [
              {
                label: "General",
                command: "Project settings",
                href: link(project, "settings", "general"),
                icon: Settings,
              },
            ]
          : []),
        ...feA
          .projectSettingsLinks(project)
          .filter((item) => item.label === "Webhooks"),
        ...(owner
          ? [
              {
                label: "Access tokens",
                command: "Project tokens",
                href: link(project, "settings", "access_tokens"),
                icon: Ticket,
              },
            ]
          : []),
        ...(maintainer
          ? [
              {
                label: "Repository",
                suffix: "settings",
                command: "Repository settings",
                href: link(project, "settings", "repository"),
                icon: ShieldCheck,
              },
              {
                label: "Merge requests",
                suffix: "settings",
                command: "Merge request settings",
                href: link(project, "settings", "merge_requests"),
                icon: GitMerge,
              },
              {
                label: "CI/CD",
                suffix: "settings",
                command: "CI/CD settings",
                href: link(project, "settings", "ci_cd"),
                icon: Settings,
              },
            ]
          : []),
        ...feA
          .projectSettingsLinks(project)
          .filter((item) => item.label !== "Webhooks"),
        ...contentLinks(project, "settings"),
        ...(maintainer
          ? [
              {
                label: "AI",
                suffix: "settings",
                command: "AI settings",
                href: link(project, "settings", "ai"),
                icon: Sparkles,
              },
            ]
          : []),
      ],
    },
  ]);
}

function groupSections(group: Group): NavSection[] {
  const to = (...parts: string[]) =>
    "/" + group.full_path + "/-/" + parts.join("/");
  const settings = feA.groupLinks(group);
  return nonEmpty([
    {
      id: "manage",
      label: "Manage",
      icon: Users,
      items: [
        {
          label: "Members",
          command: "Group members",
          href: to("settings", "members"),
          icon: Users,
        },
        { label: "Labels", href: to("labels"), icon: Tag },
      ],
    },
    {
      id: "plan",
      label: "Plan",
      icon: SquareKanban,
      routes: /^(issues|milestones|boards)(\/|$)/,
      items: [
        { label: "Issues", href: to("issues"), icon: CircleDot },
        ...groupContentLinks(group),
        { label: "Milestones", href: to("milestones"), icon: Milestone },
      ],
    },
    {
      id: "code",
      label: "Code",
      icon: Code2,
      routes: /^merge_requests(\/|$)/,
      items: [
        { label: "Merge requests", href: to("merge_requests"), icon: GitMerge },
      ],
    },
    {
      id: "settings",
      label: "Settings",
      icon: Settings,
      routes: /^settings\/(?!members$)/,
      items: [
        ...(group.access_level >= 50
          ? [
              {
                label: "General",
                command: "Group settings",
                href: to("settings", "general"),
                icon: Settings,
              },
            ]
          : []),
        ...settings.filter((item) => item.label === "Webhooks"),
        ...(group.access_level >= 40
          ? [
              {
                label: "CI/CD",
                suffix: "settings",
                command: "CI/CD settings",
                href: to("settings", "ci_cd"),
                icon: Settings,
              },
            ]
          : []),
        ...settings.filter((item) => item.label !== "Webhooks"),
      ],
    },
  ]);
}

const PERSON_ICONS: Record<Tab, LucideIcon> = {
  activity: History,
  groups: Users,
  contributed: FolderGit2,
  projects: Folders,
  snippets: Scissors,
};

const YOUR_WORK: NavLink[] = [
  { href: "/", label: "Projects", icon: Folders },
  { href: "/explore", label: "Groups", icon: Users },
  { href: "/dashboard/todos", label: "To-Do List", icon: ListTodo },
];

const adminItems = {
  users: {
    href: "/-/admin/users",
    label: "Users",
    command: "Admin · Users",
    icon: UserPlus,
  },
  runners: {
    href: "/-/admin/runners",
    label: "Runners",
    command: "Admin · Runners",
    icon: Server,
  },
  pipelines: {
    href: "/-/admin/pipelines",
    label: "Pipelines",
    command: "Admin · Pipelines",
    icon: GitBranch,
  },
  jobs: {
    href: "/-/admin/jobs",
    label: "Jobs",
    command: "Admin · Jobs",
    icon: ListTodo,
  },
  variables: {
    href: "/-/admin/ci_cd",
    label: "CI/CD variables",
    command: "Admin · CI/CD variables",
    icon: Variable,
  },
  audit: {
    href: "/-/admin/audit",
    label: "Audit events",
    icon: ScrollText,
  },
  settings: {
    href: "/-/admin/settings",
    label: "General",
    suffix: "settings",
    command: "Admin · Settings",
    icon: Settings,
  },
  telegram: {
    href: "/-/admin/telegram",
    label: "Telegram",
    suffix: "settings",
    command: "Admin · Telegram",
    icon: Send,
  },
  ai: {
    href: "/-/admin/ai",
    label: "AI",
    suffix: "settings",
    command: "Admin · AI",
    icon: Sparkles,
  },
} satisfies Record<string, NavLink>;

/** Network and Registry, from the search feature's admin links. */
const adminNetworkAndRegistry: NavLink[] = feA.adminLinks.map((item) => ({
  ...item,
  label: item.label.replace(/^Admin · /, ""),
  command: item.label,
}));

/** The Admin area split into GitLab's Overview, CI/CD, Monitoring and Settings. */
function adminSections(): NavSection[] {
  return [
    {
      id: "overview",
      label: "Overview",
      icon: ChartNoAxesColumn,
      items: [adminItems.users],
    },
    {
      id: "ci_cd",
      label: "CI/CD",
      icon: Rocket,
      items: [
        adminItems.runners,
        adminItems.pipelines,
        adminItems.jobs,
        adminItems.variables,
      ],
    },
    {
      id: "monitoring",
      label: "Monitoring",
      icon: ScrollText,
      items: [adminItems.audit],
    },
    {
      id: "settings",
      label: "Settings",
      icon: Settings,
      routes: /^\/-\/admin\/settings(\/|$)/,
      items: [
        adminItems.settings,
        ...adminNetworkAndRegistry,
        adminItems.telegram,
        adminItems.ai,
      ],
    },
  ];
}

/** Admin pages as one section, for admins working in another context. */
function adminSection(): NavSection {
  return {
    id: "admin",
    label: "Admin area",
    icon: Wrench,
    items: adminSections().flatMap((section) => section.items),
  };
}

const PROFILE_GROUPS: { id: string; label: string; hrefs: string[] }[] = [
  {
    id: "profile",
    label: "Profile",
    hrefs: [
      "/-/profile",
      "/-/profile/account",
      "/-/profile/appearance",
      "/-/profile/notifications",
      "/-/profile/telegram",
    ],
  },
  {
    id: "access",
    label: "Access",
    hrefs: [
      "/-/profile/password",
      "/-/profile/tokens",
      "/-/profile/mcp",
      "/-/profile/ssh-keys",
      "/-/profile/gpg-keys",
      "/-/profile/security",
      "/-/profile/sessions",
    ],
  },
];

function profileSections(user: User): NavSection[] {
  const links = profileLinks(user);
  return nonEmpty(
    PROFILE_GROUPS.map(({ id, label, hrefs }) => ({
      id,
      label,
      icon: id === "profile" ? UserRound : KeyRound,
      items: hrefs.flatMap((href) =>
        links
          .filter((item) => item.href === href)
          .map((item) => ({
            href: item.href,
            label: item.label,
            icon: item.icon,
            command: "User settings · " + item.label,
          })),
      ),
    })),
  );
}

/** Which sidebar the page shows. */
export function navContext(input: NavInput): NavContext {
  if (!input.user) return "entry";
  if (input.project) return "project";
  if (input.group) return "group";
  if (input.person) return "person";
  if (input.pathname.startsWith("/-/admin")) return "admin";
  if (input.pathname.startsWith("/-/profile")) return "profile";
  return "dashboard";
}

/** The sidebar for the current page and viewer. */
export function buildNav(input: NavInput): NavModel {
  const { user, project, group, person } = input;
  if (!user) {
    return {
      context: "entry",
      pinned: [{ href: "/login", label: "Sign in", icon: LogIn }],
      sections: [],
    };
  }
  if (user.enrollment_required && user.impersonator_id == null) {
    return {
      context: "profile",
      pinned: [
        { href: "/-/profile/security", label: "Security", icon: ShieldCheck },
      ],
      sections: [],
    };
  }
  const context = navContext(input);
  const yourWork: NavSection = {
    id: "your_work",
    label: "Your work",
    icon: FolderGit2,
    items: YOUR_WORK,
  };
  const admin = user.is_admin ? [adminSection()] : [];
  switch (context) {
    case "project":
      return {
        context,
        pinned: project
          ? [
              {
                label: "Project overview",
                href: "/" + project.full_path,
                icon: FolderGit2,
              },
              ...(project.access_level >= 20 && input.aiEnabled
                ? [
                    {
                      label: "AI chat",
                      href: link(project, "ai", "chat"),
                      icon: MessageSquareCode,
                    },
                  ]
                : []),
            ]
          : [],
        sections: [
          ...(project ? projectSections(input, project) : []),
          yourWork,
          ...admin,
        ],
      };
    case "group":
      return {
        context,
        pinned: group
          ? [
              {
                label: "Group overview",
                href: "/" + group.full_path,
                icon: Users,
              },
            ]
          : [],
        sections: [...(group ? groupSections(group) : []), yourWork, ...admin],
      };
    case "person":
      return {
        context,
        pinned: person
          ? [
              {
                label: person.name,
                command: "Profile overview",
                href: profileHref(person.username),
                icon: UserRound,
              },
              ...TABS.map((tab) => ({
                label: tab.label,
                command: person.name + " · " + tab.label,
                href: profileHref(person.username, tab.key),
                icon: PERSON_ICONS[tab.key],
              })),
            ]
          : [],
        sections: [yourWork, ...admin],
      };
    case "admin":
      return {
        context,
        pinned: [],
        sections: user.is_admin ? [...adminSections(), yourWork] : [yourWork],
      };
    case "profile":
      return {
        context,
        pinned: [],
        sections: [...profileSections(user), yourWork, ...admin],
      };
    default:
      return { context, pinned: YOUR_WORK, sections: admin };
  }
}

/** Every destination in sidebar order. */
export function navLinks(model: NavModel): NavLink[] {
  return [
    ...model.pinned,
    ...model.sections.flatMap((section) => section.items),
  ];
}

const LIST_PAGES =
  /\/-\/(ai\/chat|issues|milestones|labels|merge_requests|pipelines|pipeline_schedules|container_registry|packages|settings\/webhooks)$/;

/** The entry for this page (or the list page above it) is highlighted. */
export function isActive(href: string, pathname: string) {
  return (
    href === pathname ||
    ((LIST_PAGES.test(href) || CONTENT_SECTIONS.test(href)) &&
      pathname.startsWith(href + "/"))
  );
}

/** The section holding the current page, which opens on its own. */
export function activeSection(model: NavModel, pathname: string) {
  const byItem = model.sections.find((section) =>
    section.items.some((item) => isActive(item.href, pathname)),
  );
  if (byItem) return byItem.id;
  const sub =
    model.context === "project" || model.context === "group"
      ? pathname.split("/-/").slice(1).join("/-/")
      : pathname;
  return model.sections.find((section) => section.routes?.test(sub))?.id;
}
