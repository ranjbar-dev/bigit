import { toast } from "sonner";
import { ApiFailure } from "@/lib/api/client";
import { describeFailure } from "@/features/shared/form";

/** Why a task-list toggle was refused, in words. */
export function taskFailure(error: unknown) {
  if (error instanceof ApiFailure) {
    if (error.status === 409)
      return "This text was changed by someone else. The latest version has been loaded; try again.";
    if (error.status === 422)
      return "That task no longer exists. The latest version has been loaded.";
  }
  return "The task couldn’t be updated. " + describeFailure(error);
}

/**
 * Runs a task toggle (`PUT …/tasks {index, checked, expected}`) and always
 * refetches the text afterwards; a refusal is explained and rethrown so the
 * checkbox can be restored.
 */
export async function toggleTask(
  run: () => Promise<unknown>,
  refresh: () => Promise<unknown>,
) {
  try {
    await run();
  } catch (error) {
    toast.error(taskFailure(error));
    throw error;
  } finally {
    await refresh();
  }
}
