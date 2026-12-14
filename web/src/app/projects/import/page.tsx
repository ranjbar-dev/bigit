import { ImportProject } from "@/features/imports/form";

export default async function Import({
  searchParams,
}: {
  searchParams: Promise<{ namespace?: string }>;
}) {
  return <ImportProject parent={(await searchParams).namespace} />;
}
