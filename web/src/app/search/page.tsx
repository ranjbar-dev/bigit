import { Suspense } from "react";
import { Loading } from "@/components/ui/spinner";
import { SearchPage } from "@/features/search/page";
export const metadata = { title: "Search · BiGit" };
export default function Search() {
  return (
    <Suspense fallback={<Loading variant="page" />}>
      <SearchPage />
    </Suspense>
  );
}
