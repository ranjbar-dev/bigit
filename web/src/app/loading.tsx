import { Loading } from "@/components/ui/spinner";

/** A route's server component is still on its way: the shell stays. */
export default function RouteLoading() {
  return <Loading variant="page" />;
}
