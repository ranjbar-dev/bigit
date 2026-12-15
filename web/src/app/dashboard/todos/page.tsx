import { Suspense } from "react";
import { Loading } from "@/components/ui/spinner";
import { TodosPage } from "@/features/todos/todos";
export const metadata = { title: "To-Do List · BiGit" };
export default function Todos() {
  return (
    <Suspense fallback={<Loading variant="page" />}>
      <TodosPage />
    </Suspense>
  );
}
