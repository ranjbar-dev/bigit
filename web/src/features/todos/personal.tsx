"use client";
import { useState, type ReactNode } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { X } from "lucide-react";
import { toast } from "sonner";
import { Field, Form } from "@/features/shared/form";
import { Input, Select } from "@/components/ui/input";
import { api, read, type Models } from "@/lib/api/client";

type Todo = Models["Todo"];

/** Projects the user can read, for "Linked project" (the first 100, by ID). */
export function useLinkableProjects(enabled: boolean) {
  return useQuery({
    queryKey: ["projects", "list", "todo-links"],
    enabled,
    staleTime: 60_000,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects", { params: { query: { per_page: 100 } } }),
      ),
  });
}

/**
 * "New to-do" and "Edit to-do": a personal to-do's title, notes, due date and
 * linked project. Personal to-dos are private to their author.
 */
export function PersonalTodoDialog({
  todo,
  trigger,
  open: controlled,
  onOpenChange,
}: {
  /** The to-do to edit; a new one when absent. */
  todo?: Todo;
  trigger?: ReactNode;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const [own, setOwn] = useState(false);
  const open = controlled ?? own;
  const setOpen = onOpenChange ?? setOwn;
  const client = useQueryClient();
  const projects = useLinkableProjects(open);
  const save = useMutation({
    mutationFn: (fields: Record<string, FormDataEntryValue>) => {
      const text = (name: string) => {
        const value = fields[name];
        return typeof value === "string" ? value : "";
      };
      const project = Number(text("project_id")) || 0;
      if (todo)
        return read(
          api.PATCH("/api/v1/todos/{id}", {
            params: { path: { id: todo.id } },
            body: {
              title: text("title"),
              description: text("description"),
              due_date: text("due_date"),
              project_id: project,
            },
          }),
        );
      return read(
        api.POST("/api/v1/todos", {
          body: {
            title: text("title"),
            description: text("description") || null,
            due_date: text("due_date") || null,
            project_id: project || null,
          },
        }),
      );
    },
    onSuccess: () => {
      toast.success(todo ? "To-do updated" : "Added to your To-Do List");
      setOpen(false);
      return client.invalidateQueries({ queryKey: ["todos"] });
    },
  });
  const title = todo ? "Edit to-do" : "New to-do";
  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      {trigger && <Dialog.Trigger asChild>{trigger}</Dialog.Trigger>}
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[90vh] w-[min(94vw,32rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-y-auto rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold">
              {title}
            </Dialog.Title>
            <Dialog.Close aria-label="Close" className="text-muted">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-sm text-muted">
            Only you can see your personal to-dos.
          </Dialog.Description>
          <Form
            label={title}
            submit={todo ? "Save changes" : "Add to-do"}
            onSave={async (fields) => {
              await save.mutateAsync(fields);
            }}
          >
            <Field label="Title">
              <Input
                name="title"
                required
                maxLength={255}
                defaultValue={todo?.title ?? ""}
                autoFocus
              />
            </Field>
            <Field label="Notes" hint="Optional, plain text.">
              <textarea
                name="description"
                maxLength={10000}
                rows={4}
                defaultValue={todo?.description ?? ""}
                className="min-w-0 rounded-lg border border-zinc-300 bg-panel px-3 py-2 text-base shadow-xs sm:text-sm dark:border-zinc-600"
              />
            </Field>
            <Field label="Due date" hint="Optional.">
              <Input
                name="due_date"
                type="date"
                defaultValue={todo?.due_date ?? ""}
              />
            </Field>
            <Field
              label="Linked project"
              hint={
                projects.isError
                  ? "Your projects couldn’t be loaded."
                  : "Optional: a project this to-do is about."
              }
            >
              <Select
                name="project_id"
                defaultValue={String(todo?.project?.id ?? "")}
                key={projects.data ? "loaded" : "loading"}
              >
                <option value="">No project</option>
                {todo?.project &&
                  !projects.data?.some((p) => p.id === todo.project?.id) && (
                    <option value={todo.project.id}>
                      {todo.project.full_path}
                    </option>
                  )}
                {projects.data?.map((project) => (
                  <option key={project.id} value={project.id}>
                    {project.full_path}
                  </option>
                ))}
              </Select>
            </Field>
          </Form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
