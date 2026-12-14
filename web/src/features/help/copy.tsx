"use client";
import { useState } from "react";
import { Check, Copy } from "lucide-react";

/** Copies a help page's code block. */
export function CopyCode({ code }: { code: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      aria-label={copied ? "Copied" : "Copy code"}
      title={copied ? "Copied" : "Copy code"}
      onClick={() => {
        void navigator.clipboard.writeText(code).then(() => {
          setCopied(true);
          setTimeout(() => {
            setCopied(false);
          }, 1500);
        });
      }}
      className="absolute top-2 right-2 grid size-8 cursor-pointer place-items-center rounded-md border border-line bg-panel text-muted opacity-90 hover:text-zinc-950 focus-visible:opacity-100 dark:hover:text-zinc-50"
    >
      {copied ? (
        <Check size={15} aria-hidden />
      ) : (
        <Copy size={15} aria-hidden />
      )}
      <span className="sr-only" aria-live="polite">
        {copied ? "Copied to the clipboard" : ""}
      </span>
    </button>
  );
}
