export default function Loading() {
  return (
    <div
      role="status"
      className="h-96 w-full max-w-sm animate-pulse rounded-xl bg-panel motion-reduce:animate-none"
    >
      <span className="sr-only">Loading</span>
    </div>
  );
}
