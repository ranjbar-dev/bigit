import { Create } from "@/features/namespaces/resources";
export default async function Project({
  searchParams,
}: {
  searchParams: Promise<{ namespace?: string }>;
}) {
  return <Create kind="project" parent={(await searchParams).namespace} />;
}
