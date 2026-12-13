"use client";
import { useInfiniteQuery, type QueryKey } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { ApiFailure } from "@/lib/api/client";

type Pagination = { cursor?: number; per_page: number };

export function usePages<T>(
  queryKey: QueryKey,
  request: (query: Pagination) => Promise<{ response: Response; data?: T[] }>,
) {
  const pages = useInfiniteQuery({
    queryKey,
    initialPageParam: 0,
    queryFn: async ({ pageParam }) => {
      const { response, data } = await request({
        cursor: pageParam || undefined,
        per_page: 50,
      });
      if (!response.ok || !data) throw new ApiFailure(response.status);
      const next = Number(response.headers.get("X-Next-Cursor"));
      return {
        data,
        next:
          Number.isSafeInteger(next) && next > 0 && next !== pageParam
            ? next
            : undefined,
      };
    },
    getNextPageParam: (page) => page.next,
  });
  return {
    ...pages,
    items: pages.data?.pages.flatMap((page) => page.data) ?? [],
  };
}

export function LoadMore({
  list,
}: {
  list: {
    hasNextPage: boolean;
    isFetchingNextPage: boolean;
    fetchNextPage: () => Promise<unknown>;
  };
}) {
  if (!list.hasNextPage) return null;
  return (
    <Button
      type="button"
      variant="outline"
      disabled={list.isFetchingNextPage}
      onClick={() => {
        void list.fetchNextPage();
      }}
    >
      {list.isFetchingNextPage ? "Loading…" : "Load more"}
    </Button>
  );
}
