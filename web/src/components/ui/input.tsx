import type { ComponentProps } from "react";
import { cn } from "@/lib/utils";
const base =
  "h-10 min-w-0 w-full rounded-lg border border-zinc-300 bg-panel px-3 text-base font-normal shadow-xs disabled:opacity-60 aria-invalid:border-red-500 sm:text-sm dark:border-zinc-600";
export function Input({ className, ...props }: ComponentProps<"input">) {
  return <input className={cn(base, className)} {...props} />;
}
export function Select({ className, ...props }: ComponentProps<"select">) {
  return <select className={cn(base, className)} {...props} />;
}
