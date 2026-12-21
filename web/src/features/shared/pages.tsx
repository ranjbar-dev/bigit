"use client";
import { useInfiniteQuery, type QueryKey } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { ApiFailure } from "@/lib/api/client";

type Pagination = { cursor?: number; per_page: number };

/**
 * `placeholderData` that keeps the results on screen while only the filters
 * change (docs/FRONTEND.md, "Loading and transitions"): the previous data
 * stays while the new request runs, as long as the first `scope` parts of
 * the key (the resource, e.g. `["group", 7]`) are the same.
 */
export function keepWithin(queryKey: QueryKey, scope: number) {
  return <T,>(previous: T | undefined, query?: { queryKey: QueryKey }) =>
    query &&
    queryKey
      .slice(0, scope)
      .every((part, index) => Object.is(part, query.queryKey[index]))
      ? previous
      : undefined;
}

export function usePages<T>(
  queryKey: QueryKey,
  request: (query: Pagination) => Promise<{ response: Response; data?: T[] }>,
  /** Keep the previous results while filters change (see `keepWithin`). */
  options?: { scope?: number; refetchInterval?: number },
) {
  const pages = useInfiniteQuery({
    queryKey,
    placeholderData: options?.scope
      ? keepWithin(queryKey, options.scope)
      : undefined,
    refetchInterval: options?.refetchInterval,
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
      pending={list.isFetchingNextPage}
      onClick={() => {
        void list.fetchNextPage();
      }}
    >
      Load more
    </Button>
  );
}
