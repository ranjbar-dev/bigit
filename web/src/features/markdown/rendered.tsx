import { cn } from "@/lib/utils";

/**
 * Shows Markdown the server rendered and sanitized (`*_html` fields). Never
 * pass anything else: user Markdown is not rendered in the browser.
 */
export function RenderedMarkdown({
  html,
  className,
}: {
  html: string;
  className?: string;
}) {
  return (
    <div
      className={cn("md min-w-0", className)}
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}
