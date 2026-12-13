"use client";
import { useState, useEffect, type ReactNode } from "react";
import { Command } from "cmdk";
import {
  GitBranch,
  LogIn,
  Moon,
  PanelLeft,
  Search,
  Sun,
  Monitor,
} from "lucide-react";
import { useTheme } from "next-themes";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import Link from "next/link";

export function Shell({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const [compact, setCompact] = useState(false);
  const { resolvedTheme, setTheme } = useTheme();
  useEffect(() => {
    function shortcut(e: KeyboardEvent) {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setOpen((v) => !v);
      }
    }
    window.addEventListener("keydown", shortcut);
    return () => {
      window.removeEventListener("keydown", shortcut);
    };
  }, []);
  return (
    <div className="flex min-h-dvh flex-col">
      <a href="#main" className="sr-only focus:not-sr-only">
        Skip to content
      </a>
      <header className="flex h-16 items-center gap-3 border-b border-line bg-panel px-4">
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
        <Link
          href="/"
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
            setOpen(true);
          }}
        >
          <Search />
          <span className="hidden sm:inline">Commands</span>
          <kbd className="font-mono text-xs">⌘ K</kbd>
        </Button>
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
      <div className="flex flex-1">
        <nav
          aria-label="Account"
          className={cn(
            "hidden border-r border-line bg-panel p-3 md:block",
            compact ? "w-16" : "w-56",
          )}
        >
          <Link
            href="/login"
            aria-label="Sign in"
            aria-current="page"
            className="flex h-10 items-center gap-3 rounded-lg bg-indigo-50 px-3 font-medium text-accent dark:bg-indigo-400/10"
          >
            <LogIn size={16} />
            {!compact && "Sign in"}
          </Link>
        </nav>
        <main
          id="main"
          className="canvas flex flex-1 items-center justify-center p-4 sm:p-10"
        >
          {children}
        </main>
      </div>
      <Command.Dialog
        open={open}
        onOpenChange={setOpen}
        label="Commands"
        title="Commands"
        overlayClassName="fixed inset-0 bg-black/40"
        contentClassName="fixed inset-x-4 top-[20%] mx-auto max-w-md overflow-hidden rounded-xl border border-line bg-panel shadow-xl"
      >
        <Command.Input
          autoFocus
          aria-label="Filter commands"
          placeholder="Search commands"
          className="w-full border-b border-line p-4 focus-visible:-outline-offset-2"
        />
        <Command.List className="p-2">
          <Command.Empty className="p-3 text-muted">
            No matching commands
          </Command.Empty>
          {(["light", "dark", "system"] as const).map((theme, i) => {
            const Icon = [Sun, Moon, Monitor][i];
            return (
              <Command.Item
                key={theme}
                onSelect={() => {
                  setTheme(theme);
                  setOpen(false);
                }}
                className="flex cursor-pointer items-center gap-3 rounded-md p-3 data-[selected=true]:bg-indigo-50 dark:data-[selected=true]:bg-zinc-800"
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
