import { notFound } from "next/navigation";
import { HelpArticle } from "@/features/help/article";
import { loadHelpPage } from "@/features/help/loader";

export const metadata = { title: "Help · BiGit" };

export default function Page() {
  const page = loadHelpPage("index");
  if (!page) notFound();
  return <HelpArticle page={page} />;
}
