import type { WorkflowSession } from "../../models/workspace";

export function needsAttention(session: WorkflowSession): boolean {
  const { attention, validation } = session.overview;
  return attention.open_todos > 0 || attention.open_questions > 0 || attention.open_risks > 0 || validation?.state === "failed";
}
