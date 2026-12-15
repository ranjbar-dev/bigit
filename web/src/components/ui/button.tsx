import type { ComponentProps } from "react";
import { Slot } from "@radix-ui/react-slot";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";
import { Spinner } from "./spinner";
const buttonVariants = cva(
  "inline-flex cursor-pointer items-center justify-center gap-2 rounded-lg text-sm font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-60 [&_svg]:size-4",
  {
    variants: {
      variant: {
        default: "bg-indigo-600 text-white hover:bg-indigo-700",
        ghost: "hover:bg-zinc-100 dark:hover:bg-zinc-800",
        outline:
          "border border-line bg-panel hover:bg-zinc-100 dark:hover:bg-zinc-800",
      },
      size: { default: "h-10 px-4", icon: "size-10" },
    },
    defaultVariants: { variant: "default", size: "default" },
  },
);
export function Button({
  asChild = false,
  pending = false,
  variant,
  size,
  className,
  children,
  disabled,
  ...props
}: ComponentProps<"button"> &
  VariantProps<typeof buttonVariants> & {
    asChild?: boolean;
    /**
     * Busy (saving, loading more): disabled, with a spinner over the label.
     * The label stays in place, invisible, so the button keeps its width and
     * its accessible name.
     */
    pending?: boolean;
  }) {
  if (pending && !asChild)
    return (
      <button
        className={cn(buttonVariants({ variant, size, className }), "relative")}
        disabled
        {...props}
      >
        <span className="inline-flex items-center gap-2 opacity-0">
          {children}
        </span>
        <span className="absolute inset-0 flex items-center justify-center">
          <Spinner size="sm" />
        </span>
      </button>
    );
  const Comp = asChild ? Slot : "button";
  return (
    <Comp
      className={cn(buttonVariants({ variant, size, className }))}
      disabled={disabled}
      {...props}
    >
      {children}
    </Comp>
  );
}
