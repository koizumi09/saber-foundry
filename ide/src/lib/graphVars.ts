export interface GraphVariableDef {
  id: string;
  name: string;
  type: string;
  capacity: number;
}

export const DEFAULT_QUEUE_CAPACITY = 64;

export function parseGraphVars(raw: string | null): GraphVariableDef[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return [];
    const vars = (parsed as Record<string, unknown>).variables;
    if (!Array.isArray(vars)) return [];
    const result: GraphVariableDef[] = [];
    for (const item of vars) {
      if (!item || typeof item !== "object" || Array.isArray(item)) continue;
      const obj = item as Record<string, unknown>;
      const id = typeof obj.id === "string" ? obj.id : "";
      const name = typeof obj.name === "string" ? obj.name : "";
      const type = typeof obj.type === "string" ? obj.type : "queue";
      if (!id || !name) continue;
      const init = obj.initializer;
      const rawCapacity =
        init && typeof init === "object" && !Array.isArray(init)
          ? (init as Record<string, unknown>).capacity
          : undefined;
      const capacity =
        typeof rawCapacity === "number" && Number.isInteger(rawCapacity) && rawCapacity > 0
          ? rawCapacity
          : DEFAULT_QUEUE_CAPACITY;
      result.push({ id, name, type, capacity });
    }
    return result;
  } catch {
    return [];
  }
}

export function serializeGraphVars(variables: GraphVariableDef[]): string {
  return `${JSON.stringify(
    {
      version: 1,
      variables: variables.map((variable) => ({
        id: variable.id,
        name: variable.name,
        type: variable.type,
        initializer: { kind: "queue", capacity: variable.capacity },
      })),
    },
    null,
    2,
  )}\n`;
}
