export interface SignalOutputDef {
  name: string;
  type: string;
}

export interface GraphSignalDef {
  id: string;
  name: string;
  outputs: SignalOutputDef[];
  passthrough: boolean;
}

export interface GraphSignalIssue {
  code: string;
  severity: "error" | "warning";
  message: string;
}

export interface GraphSignalsParseResult {
  signals: GraphSignalDef[];
  issues: GraphSignalIssue[];
  loaded: boolean;
}

export const LEGACY_SIGNAL_OUTPUTS: SignalOutputDef[] = [{ name: "payload", type: "any" }];

const SUPPORTED_TYPE = /^(?:bool|int|float|string|bytes|any|queue|callable|job)$/;

function isValidOutputType(typeName: string): boolean {
  const text = typeName.trim();
  if (!text) return false;
  if (SUPPORTED_TYPE.test(text)) return true;
  if (text.startsWith("list<") && text.endsWith(">")) {
    return isValidOutputType(text.slice(5, -1));
  }
  if (text.startsWith("map<") && text.endsWith(">")) {
    const inner = text.slice(4, -1);
    const comma = inner.indexOf(",");
    if (comma === -1) return false;
    return inner.slice(0, comma).trim() === "string" && isValidOutputType(inner.slice(comma + 1));
  }
  return false;
}

export function parseGraphSignalsDetailed(raw: string | null): GraphSignalsParseResult {
  if (raw === null) {
    return { signals: [], issues: [], loaded: false };
  }
  const issues: GraphSignalIssue[] = [];
  const pushIssue = (code: string, message: string) => {
    issues.push({ code, severity: "error", message: `flow.signals: ${message}` });
  };
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    pushIssue(
      "signals-invalid",
      `invalid signal declarations JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
    return { signals: [], issues, loaded: true };
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    pushIssue("signals-invalid", "root must be a JSON object");
    return { signals: [], issues, loaded: true };
  }
  const root = parsed as Record<string, unknown>;
  if ((root.version ?? 1) !== 1) {
    pushIssue("signals-version", `unsupported signals version ${JSON.stringify(root.version)}`);
  }
  const rawSignals = root.signals ?? [];
  if (!Array.isArray(rawSignals)) {
    pushIssue("signals-invalid", "'signals' must be an array");
    return { signals: [], issues, loaded: true };
  }
  const signals: GraphSignalDef[] = [];
  const seenIds = new Set<string>();
  const seenNames = new Set<string>();
  rawSignals.forEach((item, index) => {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      pushIssue("signals-invalid", `signals[${index}] must be an object`);
      return;
    }
    const obj = item as Record<string, unknown>;
    const id = typeof obj.id === "string" ? obj.id.trim() : "";
    const name = typeof obj.name === "string" ? obj.name.trim() : "";
    if (!id) {
      pushIssue("signals-invalid", `signals[${index}].id must be a non-empty string`);
      return;
    }
    if (!name) {
      pushIssue("signals-invalid", `signal '${id}' needs a non-empty name`);
      return;
    }
    if (seenIds.has(id) || seenNames.has(name)) {
      pushIssue("signals-duplicate", `duplicate signal id '${id}' or name '${name}'`);
      return;
    }
    const rawPassthrough = obj.passthrough;
    let passthrough = false;
    if (rawPassthrough !== undefined) {
      if (typeof rawPassthrough === "boolean") passthrough = rawPassthrough;
      else pushIssue("signals-passthrough", `signal '${name}' passthrough must be a boolean`);
    }
    const rawOutputs = obj.outputs;
    let outputs: SignalOutputDef[] = [];
    if (rawOutputs === undefined || rawOutputs === null) {
      outputs = [{ name: "payload", type: "any" }];
    } else if (!Array.isArray(rawOutputs)) {
      pushIssue("signals-invalid", `signal '${name}' outputs must be an array`);
      return;
    } else {
      const seenOutputs = new Set<string>();
      for (const [outputIndex, rawOutput] of rawOutputs.entries()) {
        if (!rawOutput || typeof rawOutput !== "object" || Array.isArray(rawOutput)) {
          pushIssue("signals-invalid", `signal '${name}' outputs[${outputIndex}] must be an object`);
          continue;
        }
        const outputObj = rawOutput as Record<string, unknown>;
        const outputName =
          typeof outputObj.name === "string" ? outputObj.name.trim() : "";
        const outputType =
          typeof outputObj.type === "string" ? outputObj.type.trim() : "";
        if (!outputName) {
          pushIssue("signals-output", `signal '${name}' outputs[${outputIndex}] needs a non-empty name`);
          continue;
        }
        if (!outputType) {
          pushIssue("signals-output", `signal '${name}' output '${outputName}' needs a type`);
          continue;
        }
        if (!isValidOutputType(outputType)) {
          pushIssue("signals-output", `signal '${name}' output '${outputName}' has unsupported type '${outputType}'`);
          continue;
        }
        if (seenOutputs.has(outputName)) {
          pushIssue("signals-output", `signal '${name}' duplicates output name '${outputName}'`);
          continue;
        }
        seenOutputs.add(outputName);
        outputs.push({ name: outputName, type: outputType });
      }
    }
    seenIds.add(id);
    seenNames.add(name);
    signals.push({ id, name, outputs, passthrough });
  });
  return { signals, issues, loaded: true };
}

export function parseGraphSignals(raw: string | null): GraphSignalDef[] {
  return parseGraphSignalsDetailed(raw).signals;
}

export function serializeGraphSignals(signals: GraphSignalDef[]): string {
  return `${JSON.stringify(
    {
      version: 1,
      signals: signals.map((signal) => ({
        id: signal.id,
        name: signal.name,
        passthrough: signal.passthrough,
        outputs: signal.outputs.map((output) => ({
          name: output.name,
          type: output.type,
        })),
      })),
    },
    null,
    2,
  )}\n`;
}

export function findSignalById(
  signals: GraphSignalDef[],
  id: string | null | undefined,
): GraphSignalDef | undefined {
  if (!id) return undefined;
  return signals.find((signal) => signal.id === id);
}

export function findSignalByName(
  signals: GraphSignalDef[],
  name: string | null | undefined,
): GraphSignalDef | undefined {
  if (!name) return undefined;
  return signals.find((signal) => signal.name === name);
}

export function legacySignalDef(name: string): GraphSignalDef {
  return {
    id: name,
    name,
    outputs: LEGACY_SIGNAL_OUTPUTS,
    passthrough: false,
  };
}
