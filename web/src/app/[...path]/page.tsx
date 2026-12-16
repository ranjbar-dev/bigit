import { notFound } from "next/navigation";
import { Overview } from "@/features/namespaces/resources";
import { decodeRoute, repositoryRoute } from "@/features/repository/model";
import { planningRoute } from "@/features/issues/model";
import { mergeRequestRoute } from "@/features/merge_requests/model";
import { ciRoute } from "@/features/ci/model";
import { aiRoute } from "@/features/ai/model";
import { registryRoute } from "@/features/registry/model";
import { webhooksRoute } from "@/features/webhooks/model";
import { contentRoute } from "@/features/content/routes";
export default async function Resource({
  params,
}: {
  params: Promise<{ path: string[] }>;
}) {
  const path = decodeRoute((await params).path);
  if (!path) notFound();
  const index = path.indexOf("-");
  const parts = index < 0 ? path : path.slice(0, index);
  const route = index < 0 ? [] : path.slice(index + 1);
  if (
    !parts.length ||
    parts.length > 11 ||
    parts.some((part) => !/^[a-z0-9][a-z0-9_-]{0,62}$/.test(part)) ||
    (index >= 0 && !route.length) ||
    !(
      repositoryRoute(route) ||
      planningRoute(route) ||
      mergeRequestRoute(route) ||
      ciRoute(route) ||
      aiRoute(route) ||
      registryRoute(route) ||
      webhooksRoute(route) ||
      contentRoute(route)
    )
  )
    notFound();
  return (
    <Overview
      path={parts.join("/")}
      members={route[0] === "settings" && route[1] === "members"}
      settings={route[0] === "settings" && route[1] === "general"}
      route={route}
    />
  );
}
