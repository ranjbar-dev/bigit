import { notFound } from "next/navigation";
import { PersonalSnippets } from "@/features/snippets/pages";

export const metadata = { title: "Snippets · BiGit" };

export default async function Page({
  params,
}: {
  params: Promise<{ rest?: string[] }>;
}) {
  const route = (await params).rest ?? [];
  const [argument, action] = route;
  if (
    route.length > 2 ||
    (route.length > 0 &&
      argument !== "new" &&
      !/^[1-9]\d{0,17}$/.test(argument)) ||
    (argument === "new" && route.length > 1) ||
    (route.length === 2 && action !== "edit")
  )
    notFound();
  return <PersonalSnippets route={route} />;
}
