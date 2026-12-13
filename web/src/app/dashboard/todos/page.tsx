import { Suspense } from "react";
import { Skeleton } from "@/features/shared/form";
import { TodosPage } from "@/features/todos/todos";
export const metadata = { title: "To-Do List · BiGit" };
export default function Todos() {
  return (
    <Suspense fallback={<Skeleton />}>
      <TodosPage />
    </Suspense>
  );
}
