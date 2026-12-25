import type { NodeDefinition, ProjectModel } from "../types";
import type { CanvasDiagnosticsContext, CanvasSeverity } from "./context";
import type { CanvasDiagnostic, CanvasGraph, CanvasNode, CanvasPin, CanvasWire } from "./types";
import { inferLiteralType } from "./literals";
import { RESOURCE_TYPES } from "../languages";
import type { GraphVariableDef } from "../graphVars";
import {
  findSignalById,
  findSignalByName,
  type GraphSignalDef,
  type SignalOutputDef,
} from "../graphSignals";
import {
  dynamicExecSideForBuiltin,
  MIN_VARIABLE_EXEC_PINS,
} from "./layout";
import { reachableNodeIds } from "./order";

function add(
  diagnostics: CanvasDiagnostic[],
  severity: CanvasDiagnostic["severity"],
  code: string,
  message: string,
  elementId: string | null = null,
): void {
  diagnostics.push({ severity, code, message, elementId });
}

export function countPins(
  pins: CanvasPin[],
  kind: CanvasPin["kind"],
  side: CanvasPin["side"],
): CanvasPin[] {
  return pins.filter((pin) => pin.kind === kind && pin.side === side);
}

function pinSpecsFromSignalOutputs(
  outputs: SignalOutputDef[],
): Array<{ name: string; type: string }> {
  return outputs.map((output) => ({ name: output.name, type: output.type }));
}

function inferSignalSpecsFromPins(actualPins: CanvasPin[]): Array<{ name: string; type: string }> {
  return actualPins.map((pin, index) => ({
    name: (pin.label ?? "").trim() || (actualPins.length === 1 ? "payload" : `value${index}`),
    type: "any",
  }));
}

function definitionCounts(definition: NodeDefinition): {
  execIn: number;
  execOut: number;
  dataIn: number;
  dataOut: number;
} {
  const hasError = definition.error !== null;
  return {
    execIn: definition.exec.in,
    execOut: definition.exec.out + (hasError ? 1 : 0),
    dataIn: definition.inputs.length,
    dataOut: definition.outputs.length + (hasError ? 1 : 0),
  };
}

function validatePinLabels(
  diagnostics: CanvasDiagnostic[],
  nodeId: string,
  pins: CanvasPin[],
  specs: Array<{ name: string }>,
  sideLabel: "input" | "output",
): void {
  if (specs.length === 1) {
    const pin = pins[0];
    if (pin && pin.label !== null && pin.label !== specs[0].name) {
      add(
        diagnostics,
        "error",
        "data-label-mismatch",
        `data ${sideLabel} pin '${pin.id}' on node '${nodeId}' is labeled '${pin.label}' but expected '${specs[0].name}'`,
        pin.id,
      );
    }
    return;
  }
  const expectedNames = specs.map((spec) => spec.name);
  const seen = new Set<string>();
  for (const pin of pins) {
    if (pin.label === null) {
      add(
        diagnostics,
        "error",
        "data-pin-missing-label",
        `data ${sideLabel} pin '${pin.id}' on node '${nodeId}' needs a label`,
        pin.id,
      );
      continue;
    }
    if (seen.has(pin.label)) {
      add(
        diagnostics,
        "error",
        "data-pin-duplicate-label",
        `data ${sideLabel} pin '${pin.id}' on node '${nodeId}' duplicates label '${pin.label}'`,
        pin.id,
      );
      continue;
    }
    if (!expectedNames.includes(pin.label)) {
      add(
        diagnostics,
        "error",
        "data-pin-unknown-label",
        `data ${sideLabel} pin '${pin.id}' on node '${nodeId}' has unknown label '${pin.label}'`,
        pin.id,
      );
      continue;
    }
    seen.add(pin.label);
  }
}

export interface CanvasGraphVarsContext {
  variables: GraphVariableDef[];
  loaded: boolean;
  signals?: GraphSignalDef[];
  signalsLoaded?: boolean;
}

export function validateCanvasGraph(
  graph: CanvasGraph,
  project: ProjectModel | null,
  graphPath?: string | null,
  varsContext?: CanvasGraphVarsContext,
): CanvasDiagnostic[] {
  const diagnostics: CanvasDiagnostic[] = [];
  const nodeById = new Map(graph.nodes.map((node) => [node.id, node]));
  const pinInfo = new Map<
    string,
    { node: (typeof graph.nodes)[number]; pin: CanvasPin }
  >();
  for (const node of graph.nodes) {
    for (const pin of node.pins) {
      pinInfo.set(pin.id, { node, pin });
    }
  }

  const startNodes = graph.nodes.filter((node) => node.title === "start");
  if (startNodes.length === 0) {
    add(diagnostics, "error", "start-missing", "graph must contain exactly one built-in node titled 'start'");
  } else if (startNodes.length > 1) {
    add(
      diagnostics,
      "error",
      "start-multiple",
      `graph must contain exactly one built-in node titled 'start', found ${startNodes.length}`,
    );
  }

  for (const node of graph.nodes) {
    let effectiveInputSpecs: Array<{ name: string; type: string }> | null = null;
    let effectiveOutputSpecs: Array<{ name: string; type: string }> | null = null;
    if (!node.definition) {
      add(
        diagnostics,
        "error",
        "unknown-node",
        `graph node '${node.id}' references unknown catalog node '${node.title}'`,
        node.id,
      );
    } else {
      for (const issue of node.definition.issues) {
        add(diagnostics, issue.severity, issue.code, issue.message, node.id);
      }
    }

    if (node.title === "start") {
      const execIns = countPins(node.pins, "exec", "input");
      const execOuts = countPins(node.pins, "exec", "output");
      const dataIns = countPins(node.pins, "data", "input");
      const dataOuts = countPins(node.pins, "data", "output");
      if (execIns.length > 0) {
        add(diagnostics, "error", "start-exec-inputs-not-allowed", "start node must not have exec inputs", node.id);
      }
      if (execOuts.length !== 1) {
        add(
          diagnostics,
          "error",
          "start-exec-output-count-mismatch",
          `start node must have exactly 1 exec output, found ${execOuts.length}`,
          node.id,
        );
      }
      if (dataIns.length > 0) {
        add(diagnostics, "error", "start-data-inputs-not-allowed", "start node must not have data inputs", node.id);
      }
      const inputNames = new Set<string>();
      for (const pin of dataOuts) {
        const name = (pin.label ?? "").trim();
        const type = (pin.type ?? "").trim();
        if (!name) {
          add(
            diagnostics,
            "error",
            "start-input-name-missing",
            `start input pin '${pin.id}' needs a name`,
            pin.id,
          );
        } else if (inputNames.has(name)) {
          add(
            diagnostics,
            "error",
            "start-input-duplicate-name",
            `start node '${node.id}' has duplicate input name '${name}'`,
            pin.id,
          );
        } else {
          inputNames.add(name);
        }
        if (!type) {
          add(
            diagnostics,
            "error",
            "start-input-type-missing",
            `start input '${name || pin.id}' needs a type`,
            pin.id,
          );
        }
      }
      continue;
    }

    if (node.title === "return") {
      if (countPins(node.pins, "exec", "input").length !== 1) {
        add(
          diagnostics,
          "error",
          "return-exec-input-count-mismatch",
          `return node '${node.id}' must have exactly 1 exec input`,
          node.id,
        );
      }
      if (countPins(node.pins, "exec", "output").length > 0) {
        add(
          diagnostics,
          "error",
          "return-exec-outputs-not-allowed",
          `return node '${node.id}' must not have exec outputs`,
          node.id,
        );
      }
      if (countPins(node.pins, "data", "output").length > 0) {
        add(
          diagnostics,
          "error",
          "return-data-outputs-not-allowed",
          `return node '${node.id}' must not have data outputs`,
          node.id,
        );
      }
      const outputNames = new Set<string>();
      for (const pin of countPins(node.pins, "data", "input")) {
        const name = (pin.label ?? "").trim();
        const type = (pin.type ?? "").trim();
        if (!name) {
          add(
            diagnostics,
            "error",
            "return-output-name-missing",
            `return output pin '${pin.id}' needs a name`,
            pin.id,
          );
        } else if (outputNames.has(name)) {
          add(
            diagnostics,
            "error",
            "return-output-duplicate-name",
            `return node '${node.id}' has duplicate output name '${name}'`,
            pin.id,
          );
        } else {
          outputNames.add(name);
        }
        if (!type) {
          add(
            diagnostics,
            "error",
            "return-output-type-missing",
            `return output '${name || pin.id}' needs a type`,
            pin.id,
          );
        }
      }
      continue;
    }

    if (node.title === "literal" && (node.literalValue === null || node.literalValue.trim() === "")) {
      add(
        diagnostics,
        "error",
        "literal-value-missing",
        `built-in literal node '${node.id}' needs a text value inside its rectangle`,
        node.id,
      );
    }

    if (node.title === "var" || node.title === "var_set") {
      const variableName = (node.variableName ?? "").trim();
      if (!variableName) {
        add(
          diagnostics,
          "error",
          "var-name-missing",
          `built-in ${node.title} node '${node.id}' needs a graph variable reference`,
          node.id,
        );
      } else if (varsContext) {
        if (!varsContext.loaded) {
          add(
            diagnostics,
            "error",
            "vars-missing",
            `graph has ${node.title} node '${node.id}' referencing '${variableName}' but the .vars sidecar is missing`,
            node.id,
          );
        }
        const variable = varsContext.variables.find((item) => item.name === variableName);
        if (!variable) {
          add(
            diagnostics,
            "error",
            "var-unknown",
            `${node.title} node '${node.id}' references unknown graph variable '${variableName}'`,
            node.id,
          );
        } else if (node.title === "var_set" && variable.kind === "queue") {
          add(
            diagnostics,
            "error",
            "var-type",
            `var_set node '${node.id}' cannot set queue variable '${variableName}'; use queue nodes instead`,
            node.id,
          );
        } else if (node.title === "var") {
          effectiveOutputSpecs = [{ name: variableName, type: variable.type }];
          const outputPin = countPins(node.pins, "data", "output")[0];
          if (outputPin && outputPin.type !== variable.type) {
            add(
              diagnostics,
              "error",
              "var-type-mismatch",
              `var node '${node.id}' output pin type '${outputPin.type}' does not match variable '${variableName}' type '${variable.type}'`,
              outputPin.id,
            );
          }
        } else {
          const spec = { name: variableName, type: variable.type };
          effectiveInputSpecs = [spec];
          effectiveOutputSpecs = [spec];
          const inputPin = countPins(node.pins, "data", "input")[0];
          if (inputPin && inputPin.type !== variable.type) {
            add(
              diagnostics,
              "error",
              "var-type-mismatch",
              `var_set node '${node.id}' input pin type '${inputPin.type}' does not match variable '${variableName}' type '${variable.type}'`,
              inputPin.id,
            );
          }
          const outputPin = countPins(node.pins, "data", "output")[0];
          if (outputPin && outputPin.type !== variable.type) {
            add(
              diagnostics,
              "error",
              "var-type-mismatch",
              `var_set node '${node.id}' output pin type '${outputPin.type}' does not match variable '${variableName}' type '${variable.type}'`,
              outputPin.id,
            );
          }
        }
      }
    }

    if (node.title === "emit" || node.title === "listen") {
      const signalId = (node.signalId ?? "").trim();
      const eventName = (node.eventName ?? "").trim();
      if (!signalId && !eventName) {
        add(
          diagnostics,
          "error",
          "event-name-missing",
          `built-in event node '${node.id}' (${node.title}) needs a signal reference`,
          node.id,
        );
      }
      if (varsContext?.signals) {
        const declared = signalId
          ? findSignalById(varsContext.signals, signalId)
          : findSignalByName(varsContext.signals, eventName);
        if (declared) {
          const specs = pinSpecsFromSignalOutputs(declared.outputs);
          if (node.title === "emit") {
            effectiveInputSpecs = specs;
            effectiveOutputSpecs = [];
          } else {
            effectiveInputSpecs = [];
            effectiveOutputSpecs = specs;
          }
        } else if (signalId) {
          add(
            diagnostics,
            "warning",
            "signal-unresolved",
            `built-in event node '${node.id}' (${node.title}) references unresolved signal '${signalId}'`,
            node.id,
          );
          const actualPins = countPins(
            node.pins,
            "data",
            node.title === "emit" ? "input" : "output",
          );
          const specs = inferSignalSpecsFromPins(actualPins);
          if (node.title === "emit") {
            effectiveInputSpecs = specs;
            effectiveOutputSpecs = [];
          } else {
            effectiveInputSpecs = [];
            effectiveOutputSpecs = specs;
          }
        } else if (varsContext.signalsLoaded && eventName) {
          add(
            diagnostics,
            "warning",
            "signal-unresolved",
            `built-in event node '${node.id}' (${node.title}) references unresolved signal '${eventName}'`,
            node.id,
          );
        }
      }
      if (
        node.title === "emit" &&
        node.eventMode !== undefined &&
        node.eventMode !== "sequence" &&
        node.eventMode !== "parallel"
      ) {
        add(
          diagnostics,
          "error",
          "event-mode-invalid",
          `built-in emit node '${node.id}' has invalid event mode '${node.eventMode}'`,
          node.id,
        );
      }
    }

    if (!node.definition) continue;
    const expected = definitionCounts(node.definition);
    const inputSpecs = effectiveInputSpecs ?? node.definition.inputs;
    const outputSpecs = effectiveOutputSpecs ?? node.definition.outputs;
    if (effectiveInputSpecs !== null) {
      expected.dataIn = effectiveInputSpecs.length;
    }
    if (effectiveOutputSpecs !== null) {
      expected.dataOut =
        effectiveOutputSpecs.length + (node.definition.error ? 1 : 0);
    }
    const actualExecIn = countPins(node.pins, "exec", "input");
    const actualExecOut = countPins(node.pins, "exec", "output");
    const actualDataIn = countPins(node.pins, "data", "input");
    const actualDataOut = countPins(node.pins, "data", "output");
    const dynamicSide = dynamicExecSideForBuiltin(node.title);
    if (dynamicSide === "input") {
      if (actualExecIn.length < MIN_VARIABLE_EXEC_PINS) {
        add(
          diagnostics,
          "error",
          "exec-input-count-mismatch",
          `node '${node.id}' (${node.title}) must have at least ${MIN_VARIABLE_EXEC_PINS} exec input pins, found ${actualExecIn.length}`,
          node.id,
        );
      }
      expected.execIn = actualExecIn.length;
    } else if (dynamicSide === "output") {
      if (actualExecOut.length < MIN_VARIABLE_EXEC_PINS) {
        add(
          diagnostics,
          "error",
          "exec-output-count-mismatch",
          `node '${node.id}' (${node.title}) must have at least ${MIN_VARIABLE_EXEC_PINS} exec output pins, found ${actualExecOut.length}`,
          node.id,
        );
      }
      expected.execOut = actualExecOut.length;
    }
    if (node.title === "break_tuple") {
      if (actualDataOut.length < 1) {
        add(
          diagnostics,
          "error",
          "data-output-count-mismatch",
          `node '${node.id}' (break_tuple) needs at least 1 data output pin`,
          node.id,
        );
      }
      expected.dataOut = actualDataOut.length;
    }
    const hasCallableRef =
      node.exposeReference === true &&
      node.definition.kind !== "builtin";
    if (hasCallableRef) expected.dataOut += 1;

    if (actualExecIn.length !== expected.execIn) {
      add(
        diagnostics,
        "error",
        "exec-input-count-mismatch",
        `node '${node.id}' (${node.title}) has ${actualExecIn.length} exec input pin(s) but definition expects ${expected.execIn}`,
        node.id,
      );
    }
    if (actualExecOut.length !== expected.execOut) {
      add(
        diagnostics,
        "error",
        "exec-output-count-mismatch",
        `node '${node.id}' (${node.title}) has ${actualExecOut.length} exec output pin(s) but definition expects ${expected.execOut}`,
        node.id,
      );
    }
    if (actualDataIn.length !== expected.dataIn) {
      add(
        diagnostics,
        "error",
        "data-input-count-mismatch",
        `node '${node.id}' (${node.title}) has ${actualDataIn.length} data input pin(s) but definition expects ${expected.dataIn}`,
        node.id,
      );
    }
    if (actualDataOut.length !== expected.dataOut) {
      add(
        diagnostics,
        "error",
        "data-output-count-mismatch",
        `node '${node.id}' (${node.title}) has ${actualDataOut.length} data output pin(s) but definition expects ${expected.dataOut}`,
        node.id,
      );
    }

    validatePinLabels(
      diagnostics,
      node.id,
      actualDataIn,
      inputSpecs,
      "input",
    );
    if (node.title === "break_tuple") {
      const seen = new Set<string>();
      for (const pin of actualDataOut) {
        const label = (pin.label ?? "").trim();
        if (!label) {
          add(
            diagnostics,
            "error",
            "data-pin-missing-label",
            `break_tuple output pin '${pin.id}' needs a label`,
            pin.id,
          );
        } else if (seen.has(label)) {
          add(
            diagnostics,
            "error",
            "data-pin-duplicate-label",
            `break_tuple output pin '${pin.id}' duplicates label '${label}'`,
            pin.id,
          );
        }
        seen.add(label);
      }
    } else {
      const allOutputSpecs = [
        ...outputSpecs,
        ...(hasCallableRef ? [{ name: "callable_ref" }] : []),
        ...(node.definition.error ? [node.definition.error] : []),
      ];
      validatePinLabels(diagnostics, node.id, actualDataOut, allOutputSpecs, "output");
    }
  }

  const incomingByPin = new Map<string, CanvasWire[]>();
  const outgoingByPin = new Map<string, CanvasWire[]>();
  for (const wire of graph.wires) {
    const incoming = incomingByPin.get(wire.targetPinId) ?? [];
    incoming.push(wire);
    incomingByPin.set(wire.targetPinId, incoming);
    const outgoing = outgoingByPin.get(wire.sourcePinId) ?? [];
    outgoing.push(wire);
    outgoingByPin.set(wire.sourcePinId, outgoing);
  }

  const seenLimitExecPins = new Set<string>();
  const seenLimitDataInputs = new Set<string>();
  const seenJobPins = new Set<string>();
  for (const wire of graph.wires) {
    const source = pinInfo.get(wire.sourcePinId);
    const target = pinInfo.get(wire.targetPinId);
    if (!source || !target) {
      add(
        diagnostics,
        "warning",
        "dangling-wire",
        `wire '${wire.id}' references a pin that is not on the canvas`,
        wire.id,
      );
      continue;
    }
    if (source.pin.side !== "output") {
      add(
        diagnostics,
        "error",
        "wire-source-not-output",
        `wire '${wire.id}' starts at input pin '${source.pin.id}'`,
        wire.id,
      );
    }
    if (target.pin.side !== "input") {
      add(
        diagnostics,
        "error",
        "wire-target-not-input",
        `wire '${wire.id}' ends at output pin '${target.pin.id}'`,
        wire.id,
      );
    }
    if (source.pin.kind !== target.pin.kind) {
      add(
        diagnostics,
        "error",
        "wire-kind-mismatch",
        `wire '${wire.id}' connects ${source.pin.kind} pin to ${target.pin.kind} pin`,
        wire.id,
      );
    }
    if (source.pin.kind === "data" && target.pin.kind === "data") {
      const sourceType =
        source.node.title === "literal"
          ? inferLiteralType(source.node.literalValue ?? "")
          : source.pin.type;
      const targetType =
        target.node.title === "literal"
          ? inferLiteralType(target.node.literalValue ?? "")
          : target.pin.type;
      if (sourceType !== targetType) {
        add(
          diagnostics,
          "error",
          "data-type-mismatch",
          `wire '${wire.id}' connects type ${sourceType ?? "?"} to type ${targetType ?? "?"}`,
          wire.id,
        );
      }
      const sourceIsResource = Boolean(sourceType && RESOURCE_TYPES.has(sourceType));
      const targetIsResource = Boolean(targetType && RESOURCE_TYPES.has(targetType));
      const sourceScript = source.node.definition?.kind === "script";
      const targetScript = target.node.definition?.kind === "script";
      const exposedCallableRef =
        source.pin.kind === "data" && source.pin.label === "callable_ref";
      if (
        (sourceIsResource && sourceScript && !exposedCallableRef) ||
        (targetIsResource && targetScript) ||
        (sourceIsResource && targetScript) ||
        (targetIsResource && sourceScript && !exposedCallableRef)
      ) {
        add(
          diagnostics,
          "error",
          "resource-boundary",
          `wire '${wire.id}' passes resource handle type '${sourceIsResource ? sourceType : targetType}' across a script node boundary`,
          wire.id,
        );
      }
      if (sourceType === "job") {
        const outgoing = outgoingByPin.get(source.pin.id)?.length ?? 0;
        if (outgoing > 1 && !seenJobPins.has(source.pin.id)) {
          seenJobPins.add(source.pin.id);
          add(
            diagnostics,
            "error",
            "job-multiple-consumers",
            `job output pin '${source.pin.id}' is connected to ${outgoing} consumers; a job may be awaited at most once`,
            source.pin.id,
          );
        }
        const targetTitle = target.node.title;
        const targetKind = target.node.definition?.kind;
        const allowedConsumer =
          targetTitle === "await" ||
          targetKind === "graph" ||
          targetTitle === "start" ||
          targetTitle === "return";
        if (!allowedConsumer) {
          add(
            diagnostics,
            "error",
            "job-consumer-invalid",
            `wire '${wire.id}' feeds job handle into node '${target.node.id}' (${targetTitle}); only 'await' may consume a job handle`,
            wire.id,
          );
        }
      }
    }
    if (source.pin.kind === "exec") {
      const count = outgoingByPin.get(source.pin.id)?.length ?? 0;
      if (count > 1 && !seenLimitExecPins.has(source.pin.id)) {
        seenLimitExecPins.add(source.pin.id);
        add(
          diagnostics,
          "error",
          "exec-pin-wire-limit",
          `exec pin '${source.pin.id}' is connected to more than one wire`,
          source.pin.id,
        );
      }
      const incomingCount = incomingByPin.get(source.pin.id)?.length ?? 0;
      if (incomingCount > 1 && !seenLimitExecPins.has(source.pin.id)) {
        seenLimitExecPins.add(source.pin.id);
        add(
          diagnostics,
          "error",
          "exec-pin-wire-limit",
          `exec pin '${source.pin.id}' is connected to more than one wire`,
          source.pin.id,
        );
      }
    }
    if (target.pin.kind === "data") {
      const count = incomingByPin.get(target.pin.id)?.length ?? 0;
      if (count > 1 && !seenLimitDataInputs.has(target.pin.id)) {
        seenLimitDataInputs.add(target.pin.id);
        add(
          diagnostics,
          "error",
          "data-input-multiple-wires",
          `data input pin '${target.pin.id}' has more than one incoming wire`,
          target.pin.id,
        );
      }
    }
  }

  if (startNodes.length === 1) {
    const reachable = reachableNodeIds(graph);

    for (const node of graph.nodes) {
      if (!reachable.has(node.id)) {
        add(
          diagnostics,
          "warning",
          "orphaned-node",
          `node '${node.id}' (${node.title}) is not reachable from start`,
          node.id,
        );
      }
    }
    for (const wire of graph.wires) {
      if (!reachable.has(wire.sourceNodeId) || !reachable.has(wire.targetNodeId)) {
        add(
          diagnostics,
          "warning",
          "disconnected-wire",
          `wire '${wire.id}' connects to a node that is not reachable from start`,
          wire.id,
        );
      }
    }
    for (const node of graph.nodes) {
      if (!reachable.has(node.id)) continue;
      for (const pin of node.pins) {
        if (pin.side !== "input") continue;
        if (node.title === "emit" && pin.kind === "data" && pin.label === "payload") {
          continue;
        }
        if ((incomingByPin.get(pin.id)?.length ?? 0) === 0) {
          add(
            diagnostics,
            "warning",
            "unconnected-input",
            `${pin.kind === "data" ? `data input '${pin.label ?? pin.ordinal}'` : "exec input"} pin '${pin.id}' of node '${node.id}' (${node.title}) has no incoming wire`,
            pin.id,
          );
        }
      }
    }
  }

  const deduped = new Map<string, CanvasDiagnostic>();
  for (const diagnostic of diagnostics) {
    const key = `${diagnostic.severity}|${diagnostic.code}|${diagnostic.elementId ?? ""}|${diagnostic.message}`;
    if (!deduped.has(key)) deduped.set(key, diagnostic);
  }
  return [...deduped.values()];
}

export function severityMapForGraph(
  graph: CanvasGraph,
  diagnostics: CanvasDiagnostic[],
): { nodeSeverity: Map<string, CanvasSeverity>; edgeSeverity: Map<string, CanvasSeverity>; pinSeverity: Map<string, CanvasSeverity> } {
  const nodeSeverity = new Map<string, CanvasSeverity>();
  const edgeSeverity = new Map<string, CanvasSeverity>();
  const pinSeverity = new Map<string, CanvasSeverity>();
  const pinOwner = new Map<string, string>();
  for (const node of graph.nodes) {
    for (const pin of node.pins) pinOwner.set(pin.id, node.id);
  }
  const nodeIds = new Set(graph.nodes.map((node) => node.id));
  const edgeIds = new Set(graph.wires.map((wire) => wire.id));
  const set = (map: Map<string, CanvasSeverity>, key: string, severity: CanvasSeverity) => {
    if (map.get(key) !== "error") map.set(key, severity);
  };
  for (const diagnostic of diagnostics) {
    const id = diagnostic.elementId;
    if (!id) continue;
    if (edgeIds.has(id)) {
      set(edgeSeverity, id, diagnostic.severity);
    } else if (nodeIds.has(id)) {
      set(nodeSeverity, id, diagnostic.severity);
    } else if (pinOwner.has(id)) {
      set(pinSeverity, id, diagnostic.severity);
      set(nodeSeverity, pinOwner.get(id)!, diagnostic.severity);
    }
  }
  return { nodeSeverity, edgeSeverity, pinSeverity };
}

export function buildCanvasDiagnosticContext(
  graph: CanvasGraph,
  diagnostics: CanvasDiagnostic[],
): CanvasDiagnosticsContext {
  const maps = severityMapForGraph(graph, diagnostics);
  const nodeMessages = new Map<string, string>();
  const edgeMessages = new Map<string, string>();
  const pinOwner = new Map<string, string>();
  for (const node of graph.nodes) {
    for (const pin of node.pins) pinOwner.set(pin.id, node.id);
  }
  const nodeIds = new Set(graph.nodes.map((node) => node.id));
  const edgeIds = new Set(graph.wires.map((wire) => wire.id));
  const append = (map: Map<string, string>, key: string, line: string) => {
    const existing = map.get(key);
    map.set(key, existing ? `${existing}\n${line}` : line);
  };
  for (const diagnostic of diagnostics) {
    const id = diagnostic.elementId;
    if (!id) continue;
    const line = `${diagnostic.severity.toUpperCase()} ${diagnostic.code}: ${diagnostic.message}`;
    if (edgeIds.has(id)) {
      append(edgeMessages, id, line);
    } else if (nodeIds.has(id)) {
      append(nodeMessages, id, line);
    } else if (pinOwner.has(id)) {
      append(nodeMessages, pinOwner.get(id)!, line);
    }
  }
  return { ...maps, nodeMessages, edgeMessages };
}
