export type QueueOnFull = "error" | "wait";

export interface GraphVariableDef {
  id: string;
  name: string;
  type: string;
  capacity: number;
  onFull: QueueOnFull;
}

export interface GraphVariableIssue {
  code: string;
  severity: "error" | "warning";
  message: string;
}

export interface GraphVarsParseResult {
  variables: GraphVariableDef[];
  issues: GraphVariableIssue[];
  loaded: boolean;
}

export const DEFAULT_QUEUE_CAPACITY = 64;
export const DEFAULT_QUEUE_ON_FULL: QueueOnFull = "error";
export const SUPPORTED_VARIABLE_TYPES = new Set(["queue"]);
export const SUPPORTED_ON_FULL = new Set<QueueOnFull>(["error", "wait"]);

export function parseGraphVarsDetailed(raw: string | null): GraphVarsParseResult {
  if (raw === null) {
    return { variables: [], issues: [], loaded: false };
  }
  const issues: GraphVariableIssue[] = [];
  const pushIssue = (code: string, message: string) => {
    issues.push({ code, severity: "error", message: `flow.vars: ${message}` });
  };
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    pushIssue("vars-invalid", `invalid graph variables JSON: ${error instanceof Error ? error.message : String(error)}`);
    return { variables: [], issues, loaded: true };
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    pushIssue("vars-invalid", "root must be a JSON object");
    return { variables: [], issues, loaded: true };
  }
  const root = parsed as Record<string, unknown>;
  if ((root.version ?? 1) !== 1) {
    pushIssue("vars-version", `unsupported vars version ${JSON.stringify(root.version)}`);
  }
  const vars = root.variables ?? [];
  if (!Array.isArray(vars)) {
    pushIssue("vars-invalid", "'variables' must be an array");
    return { variables: [], issues, loaded: true };
  }
  const result: GraphVariableDef[] = [];
  const seenIds = new Set<string>();
  const seenNames = new Set<string>();
  vars.forEach((item, index) => {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      pushIssue("vars-invalid", `variables[${index}] must be an object`);
      return;
    }
    const obj = item as Record<string, unknown>;
    const id = typeof obj.id === "string" ? obj.id.trim() : "";
    const name = typeof obj.name === "string" ? obj.name.trim() : "";
    const type = typeof obj.type === "string" ? obj.type : "queue";
    if (!id) {
      pushIssue("vars-invalid", `variables[${index}].id must be a non-empty string`);
      return;
    }
    if (!name) {
      pushIssue("vars-invalid", `variable '${id}' needs a non-empty name`);
      return;
    }
    if (!SUPPORTED_VARIABLE_TYPES.has(type)) {
      pushIssue("vars-type", `variable '${name}' has unsupported type '${type}'`);
      return;
    }
    if (seenIds.has(id) || seenNames.has(name)) {
      pushIssue("vars-duplicate", `duplicate variable id '${id}' or name '${name}'`);
      return;
    }
    const init =
      obj.initializer && typeof obj.initializer === "object" && !Array.isArray(obj.initializer)
        ? (obj.initializer as Record<string, unknown>)
        : {};
    const rawCapacity = init.capacity;
    let capacity = DEFAULT_QUEUE_CAPACITY;
    if (rawCapacity !== undefined) {
      if (typeof rawCapacity === "number" && Number.isInteger(rawCapacity) && rawCapacity > 0) {
        capacity = rawCapacity;
      } else {
        pushIssue("vars-capacity", `variable '${name}' capacity must be a positive integer`);
      }
    }
    const rawOnFull = init.onFull;
    let onFull: QueueOnFull = DEFAULT_QUEUE_ON_FULL;
    if (rawOnFull !== undefined) {
      if (rawOnFull === "error" || rawOnFull === "wait") {
        onFull = rawOnFull;
      } else {
        pushIssue("vars-on-full", `variable '${name}' onFull must be one of: error, wait`);
      }
    }
    seenIds.add(id);
    seenNames.add(name);
    result.push({ id, name, type, capacity, onFull });
  });
  return { variables: result, issues, loaded: true };
}

export function parseGraphVars(raw: string | null): GraphVariableDef[] {
  return parseGraphVarsDetailed(raw).variables;
}

export function serializeGraphVars(variables: GraphVariableDef[]): string {
  return `${JSON.stringify(
    {
      version: 1,
      variables: variables.map((variable) => ({
        id: variable.id,
        name: variable.name,
        type: variable.type,
        initializer: {
          kind: "queue",
          capacity: variable.capacity,
          onFull: variable.onFull ?? DEFAULT_QUEUE_ON_FULL,
        },
      })),
    },
    null,
    2,
  )}\n`;
}

export function validateGraphVariableName(
  variables: GraphVariableDef[],
  name: string,
  excludeId?: string,
): string | null {
  const trimmed = name.trim();
  if (!trimmed) return "Variable name is required.";
  if (variables.some((variable) => variable.id !== excludeId && variable.name === trimmed)) {
    return `A graph variable named '${trimmed}' already exists.`;
  }
  return null;
}

export function validateGraphVariableCapacity(capacity: number): string | null {
  if (!Number.isInteger(capacity) || capacity < 1) {
    return "Queue capacity must be a positive integer.";
  }
  return null;
}

export function renameGraphVariable(
  variables: GraphVariableDef[],
  id: string,
  name: string,
): GraphVariableDef[] {
  const trimmed = name.trim();
  const error = validateGraphVariableName(variables, trimmed, id);
  if (error) throw new Error(error);
  return variables.map((variable) =>
    variable.id === id ? { ...variable, name: trimmed } : variable,
  );
}

export function updateGraphVariable(
  variables: GraphVariableDef[],
  id: string,
  patch: Partial<Pick<GraphVariableDef, "capacity" | "onFull">>,
): GraphVariableDef[] {
  if (patch.capacity !== undefined) {
    const capacityError = validateGraphVariableCapacity(patch.capacity);
    if (capacityError) throw new Error(capacityError);
  }
  if (patch.onFull !== undefined && !SUPPORTED_ON_FULL.has(patch.onFull)) {
    throw new Error("onFull must be 'error' or 'wait'.");
  }
  return variables.map((variable) =>
    variable.id === id ? { ...variable, ...patch } : variable,
  );
}

export function removeGraphVariable(
  variables: GraphVariableDef[],
  id: string,
): GraphVariableDef[] {
  return variables.filter((variable) => variable.id !== id);
}
