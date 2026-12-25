import type { GraphVariableDef } from "./graphVars";

export interface VariablePaletteItem {
  kind: "variable";
  access: "get" | "set";
  variable: GraphVariableDef;
}

export function variableTypeLabel(variable: GraphVariableDef): string {
  if (variable.kind === "queue") return "queue";
  if (variable.language === "rust") return variable.declaredType ?? variable.type;
  return variable.type;
}

export function buildVariablePaletteItems(
  variables: GraphVariableDef[],
  query: string,
): VariablePaletteItem[] {
  const normalized = query.trim().toLowerCase();
  const items: VariablePaletteItem[] = [];
  for (const variable of variables) {
    const accesses: Array<"get" | "set"> =
      variable.kind === "queue" ? ["get"] : ["get", "set"];
    for (const access of accesses) {
      const haystack = [
        `${access} ${variable.name}`,
        variable.name,
        access,
        variable.type,
        variable.declaredType ?? "",
        variable.language ?? "",
        variable.kind,
      ]
        .join(" ")
        .toLowerCase();
      if (normalized && !haystack.includes(normalized)) continue;
      items.push({ kind: "variable", access, variable });
    }
  }
  return items;
}
