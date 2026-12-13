import { useQuery } from "@tanstack/react-query";
import { api, read } from "@/lib/api/client";
export function useAccount(enabled = true) {
  return useQuery({
    queryKey: ["user"],
    queryFn: () => read(api.GET("/api/v1/user")),
    enabled,
    staleTime: 30000,
  });
}
