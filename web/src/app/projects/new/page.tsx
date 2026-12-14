import { Create } from "@/features/namespaces/resources";
import { NewProjectTabs } from "@/features/imports/form";
export default async function Project({
  searchParams,
}: {
  searchParams: Promise<{ namespace?: string }>;
}) {
  return (
    <div className="grid min-w-0 gap-6">
      <NewProjectTabs active="blank" />
      <Create kind="project" parent={(await searchParams).namespace} />
    </div>
  );
}
