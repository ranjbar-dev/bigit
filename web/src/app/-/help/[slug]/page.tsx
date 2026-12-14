import { notFound } from "next/navigation";
import { HelpArticle } from "@/features/help/article";
import { helpPages, loadHelpPage } from "@/features/help/loader";

// Only the compiled guide pages exist; any other name is a 404.
export const dynamicParams = false;

export function generateStaticParams() {
  return helpPages().map((page) => ({ slug: page.slug }));
}

type Props = { params: Promise<{ slug: string }> };

export async function generateMetadata({ params }: Props) {
  const page = loadHelpPage((await params).slug);
  return { title: (page ? page.title : "Help") + " · Help · BiGit" };
}

export default async function Page({ params }: Props) {
  const { slug } = await params;
  // The index lives at /-/help only.
  const page = slug === "index" ? undefined : loadHelpPage(slug);
  if (!page) notFound();
  return <HelpArticle page={page} />;
}
