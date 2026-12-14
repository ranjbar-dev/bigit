"use client";
import type { ComponentProps } from "react";
import {
  CircleAlert,
  CircleCheck,
  CircleMinus,
  CircleX,
  Clock,
  LoaderCircle,
  ShieldCheck,
} from "lucide-react";
import { cn } from "@/lib/utils";
import {
  scanBadge,
  SEVERITY_LABEL,
  SEVERITY_TONE,
  severityOf,
  signatureBadge,
  type Badge as BadgeModel,
  type ScanIcon,
  type ScanSummary,
  type SignatureBadge,
  type Tone,
} from "./model";

const ICONS: Record<ScanIcon, typeof CircleCheck> = {
  check: CircleCheck,
  alert: CircleAlert,
  x: CircleX,
  spinner: LoaderCircle,
  clock: Clock,
  minus: CircleMinus,
  shield: ShieldCheck,
};

/** Status colours of FRONTEND.md, AA contrast in both themes. */
export const TONES: Record<Tone, string> = {
  success:
    "border-emerald-600/30 bg-emerald-50 text-emerald-800 dark:border-emerald-400/30 dark:bg-emerald-400/10 dark:text-emerald-300",
  warning:
    "border-amber-600/30 bg-amber-50 text-amber-800 dark:border-amber-400/30 dark:bg-amber-400/10 dark:text-amber-300",
  failed:
    "border-red-600/30 bg-red-50 text-red-800 dark:border-red-400/30 dark:bg-red-400/10 dark:text-red-300",
  running:
    "border-blue-600/30 bg-blue-50 text-blue-800 dark:border-blue-400/30 dark:bg-blue-400/10 dark:text-blue-300",
  pending:
    "border-amber-600/30 bg-amber-50 text-amber-800 dark:border-amber-400/30 dark:bg-amber-400/10 dark:text-amber-300",
  neutral:
    "border-zinc-400/40 bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300",
};

/** An icon-and-text badge; the tone is never the only signal. */
export function Badge({
  badge,
  prefix,
  className,
  ...props
}: {
  badge: BadgeModel;
  prefix?: string;
  className?: string;
} & Omit<ComponentProps<"span">, "children">) {
  const Icon = ICONS[badge.icon];
  return (
    <span
      data-tone={badge.tone}
      title={badge.detail}
      className={cn(
        "inline-flex min-h-6 max-w-full items-center gap-1 rounded-full border px-2 text-xs font-semibold",
        TONES[badge.tone],
        className,
      )}
      {...props}
    >
      <Icon
        aria-hidden
        size={14}
        className={cn(
          "shrink-0",
          badge.icon === "spinner" && "motion-safe:animate-spin",
        )}
      />
      {prefix && <span className="sr-only">{prefix}</span>}
      <span className="truncate">{badge.label}</span>
    </span>
  );
}

export function ScanBadge({ scan }: { scan: ScanSummary }) {
  return <Badge badge={scanBadge(scan)} prefix="Vulnerability scan: " />;
}

export function SignatureStatus({ signature }: { signature: SignatureBadge }) {
  return <Badge badge={signatureBadge(signature)} prefix="Signature: " />;
}

export function SeverityBadge({ severity }: { severity: string }) {
  const value = severityOf(severity);
  return (
    <Badge
      badge={{
        label: SEVERITY_LABEL[value],
        tone: SEVERITY_TONE[value],
        icon:
          value === "CRITICAL" || value === "HIGH"
            ? "x"
            : value === "MEDIUM"
              ? "alert"
              : "minus",
      }}
    />
  );
}
