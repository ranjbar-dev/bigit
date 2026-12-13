import { Create } from "@/features/namespaces/resources";
export default async function Group({
  searchParams,
}: {
  searchParams: Promise<{ parent?: string }>;
}) {
  return <Create kind="group" parent={(await searchParams).parent} />;
}
