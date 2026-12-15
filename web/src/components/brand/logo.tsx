type LogoProps = {
  variant?: "mark" | "lockup";
  size?: number;
  monochrome?: boolean;
  decorative?: boolean;
};

export function Logo({
  variant = "mark",
  size = 32,
  monochrome = false,
  decorative = false,
}: LogoProps) {
  const lockup = variant === "lockup";
  const hidden = decorative || lockup;
  const ink = monochrome ? "currentColor" : "var(--panel)";
  const mark = (
    <svg
      viewBox="0 0 16 16"
      width={size}
      height={size}
      role={hidden ? undefined : "img"}
      aria-hidden={hidden || undefined}
    >
      {!hidden && <title>BiGit</title>}
      {!monochrome && (
        <rect width="16" height="16" rx="4" fill="var(--accent)" />
      )}
      <path
        d="M4 12V4h5a2 2 0 0 1 0 4H4m5 0h1a2 2 0 0 1 0 4H4"
        fill="none"
        stroke={ink}
        strokeWidth="1.75"
      />
      <g fill={ink}>
        <circle cx="4" cy="4" r="1.75" />
        <circle cx="4" cy="12" r="1.75" />
      </g>
    </svg>
  );
  return lockup ? (
    <span
      className="inline-flex items-center font-bold tracking-tight"
      style={{ gap: size / 4, fontSize: size * 0.5625 }}
      aria-hidden={decorative || undefined}
    >
      {mark}BiGit
    </span>
  ) : (
    mark
  );
}
