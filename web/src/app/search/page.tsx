import { Suspense } from "react";
import { Skeleton } from "@/features/shared/form";
import { SearchPage } from "@/features/search/page";
export const metadata = { title: "Search · BiGit" };
export default function Search() {
  return (
    <Suspense fallback={<Skeleton />}>
      <SearchPage />
    </Suspense>
  );
}
