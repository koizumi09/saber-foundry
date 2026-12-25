export interface NewProjectInput {
  parent: string;
  name: string;
}

export interface NewProjectValidation {
  valid: boolean;
  errors: string[];
}

export function validateNewProjectInput(input: NewProjectInput): NewProjectValidation {
  const errors: string[] = [];
  const parent = input.parent.trim();
  const name = input.name.trim();
  if (!parent) {
    errors.push("Project location is required.");
  }
  if (!name) {
    errors.push("Project folder name is required.");
  } else if (name === "." || name === "..") {
    errors.push("Project folder name cannot be '.' or '..'.");
  } else if (name.includes("/") || name.includes("\\")) {
    errors.push("Project folder name must be a plain folder name without path separators.");
  }
  return { valid: errors.length === 0, errors };
}

export function joinProjectPath(parent: string, name: string): string {
  const trimmedParent = parent.trim();
  const trimmedName = name.trim();
  if (!trimmedParent) return trimmedName;
  const separator = trimmedParent.includes("\\") && !trimmedParent.includes("/") ? "\\" : "/";
  const base = trimmedParent.replace(/[\\/]+$/, "");
  if (!base) return `${separator}${trimmedName}`;
  return `${base}${separator}${trimmedName}`;
}
