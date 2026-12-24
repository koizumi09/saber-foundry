import type {
  CatalogIssue,
  ErrorExpectation,
  NodeDefinition,
  NodeIssue,
  RaiseExpectation,
  TestCase,
  NodeTestSuite,
  ProjectModel,
} from "./types";

export const TESTS_FILE = ".tests";

const CASE_KEYS = new Set(["name", "inputs", "outputs", "raises", "error"]);

function addFileIssue(
  issues: CatalogIssue[],
  testsPath: string,
  directory: string,
  message: string,
): void {
  issues.push({ catalogPath: testsPath, directory, severity: "error", message });
}

function addSuiteIssue(issues: NodeIssue[], code: string, message: string): void {
  issues.push({ severity: "error", code, message });
}

function asNonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

function parseValueMap(
  raw: unknown,
  context: string,
  issues: NodeIssue[],
): Record<string, unknown> | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    addSuiteIssue(issues, "invalid-test-input", `${context} must be an object`);
    return null;
  }
  return { ...(raw as Record<string, unknown>) };
}

function parseRaise(raw: unknown, context: string, issues: NodeIssue[]): RaiseExpectation | null {
  if (typeof raw === "string") {
    const type = asNonEmptyString(raw);
    if (!type) {
      addSuiteIssue(issues, "invalid-test-raise", `${context} must be a non-empty string`);
      return null;
    }
    return { type, messageContains: null };
  }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    addSuiteIssue(issues, "invalid-test-raise", `${context} must be a string or object`);
    return null;
  }
  const obj = raw as Record<string, unknown>;
  for (const key of Object.keys(obj)) {
    if (key !== "type" && key !== "messageContains") {
      addSuiteIssue(issues, "unknown-fields", `${context} has unknown field '${key}'`);
    }
  }
  let type: string | null = null;
  let messageContains: string | null = null;
  if (obj.type !== undefined && obj.type !== null) {
    type = asNonEmptyString(obj.type);
    if (!type) addSuiteIssue(issues, "invalid-test-raise", `${context}.type must be a non-empty string`);
  }
  if (obj.messageContains !== undefined && obj.messageContains !== null) {
    messageContains = asNonEmptyString(obj.messageContains);
    if (!messageContains) {
      addSuiteIssue(issues, "invalid-test-raise", `${context}.messageContains must be a non-empty string`);
    }
  }
  if (!type && !messageContains) {
    addSuiteIssue(issues, "invalid-test-raise", `${context} must specify 'type' and/or 'messageContains'`);
    return null;
  }
  return { type, messageContains };
}

function parseErrorExpectation(
  raw: unknown,
  context: string,
  issues: NodeIssue[],
): ErrorExpectation | null {
  if (typeof raw === "string") {
    const messageContains = asNonEmptyString(raw);
    if (!messageContains) {
      addSuiteIssue(issues, "invalid-test-error", `${context} must be a non-empty string`);
      return null;
    }
    return { messageContains };
  }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    addSuiteIssue(issues, "invalid-test-error", `${context} must be a string or object`);
    return null;
  }
  const obj = raw as Record<string, unknown>;
  for (const key of Object.keys(obj)) {
    if (key !== "messageContains") {
      addSuiteIssue(issues, "unknown-fields", `${context} has unknown field '${key}'`);
    }
  }
  const rawMessage = obj.messageContains;
  if (rawMessage === undefined || rawMessage === null) {
    return { messageContains: null };
  }
  const messageContains = asNonEmptyString(rawMessage);
  if (!messageContains) {
    addSuiteIssue(issues, "invalid-test-error", `${context}.messageContains must be a non-empty string`);
    return null;
  }
  return { messageContains };
}

export function parseTestCase(
  raw: unknown,
  context: string,
  index: number,
  issues: NodeIssue[],
): TestCase | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    addSuiteIssue(issues, "invalid-test-case", `${context} must be an object`);
    return null;
  }
  const obj = raw as Record<string, unknown>;
  for (const key of Object.keys(obj)) {
    if (!CASE_KEYS.has(key)) {
      addSuiteIssue(issues, "unknown-fields", `${context} has unknown field '${key}'`);
    }
  }
  let name = `Case ${index + 1}`;
  if (obj.name !== undefined && obj.name !== null) {
    const parsedName = asNonEmptyString(obj.name);
    if (!parsedName) {
      addSuiteIssue(issues, "invalid-test-name", `${context}.name must be a non-empty string`);
    } else {
      name = parsedName;
    }
  }
  if (!("inputs" in obj)) {
    addSuiteIssue(issues, "missing-fields", `${context}.inputs is required`);
    return null;
  }
  const inputs = parseValueMap(obj.inputs, `${context}.inputs`, issues);
  if (!inputs) return null;
  const kinds = ["outputs", "raises", "error"].filter((key) => key in obj);
  if (kinds.length !== 1) {
    addSuiteIssue(
      issues,
      "invalid-test-expectation",
      `${context} must have exactly one of 'outputs', 'raises', or 'error'`,
    );
    return null;
  }
  const testCase: TestCase = { name, inputs };
  if ("outputs" in obj) {
    const outputs = parseValueMap(obj.outputs, `${context}.outputs`, issues);
    if (!outputs) return null;
    testCase.outputs = outputs;
  } else if ("raises" in obj) {
    const raises = parseRaise(obj.raises, `${context}.raises`, issues);
    if (!raises) return null;
    testCase.raises = raises;
  } else {
    const error = parseErrorExpectation(obj.error, `${context}.error`, issues);
    if (!error) return null;
    testCase.error = error;
  }
  return testCase;
}

export interface TestsDocumentParse {
  casesByNode: Record<string, TestCase[]>;
  issues: NodeIssue[];
}

export function parseTestsDocument(rawText: string): TestsDocumentParse {
  const issues: NodeIssue[] = [];
  let data: unknown;
  try {
    data = JSON.parse(rawText);
  } catch (error) {
    addSuiteIssue(
      issues,
      "invalid-json",
      `invalid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
    return { casesByNode: {}, issues };
  }
  if (!data || typeof data !== "object" || Array.isArray(data)) {
    addSuiteIssue(issues, "invalid-tests", "tests must be a JSON object");
    return { casesByNode: {}, issues };
  }
  const top = data as Record<string, unknown>;
  for (const key of Object.keys(top)) {
    if (key !== "nodes") {
      addSuiteIssue(issues, "unknown-fields", `tests has unknown field '${key}'`);
    }
  }
  if (!top.nodes || typeof top.nodes !== "object" || Array.isArray(top.nodes)) {
    addSuiteIssue(issues, "invalid-tests", "tests.nodes must be an object");
    return { casesByNode: {}, issues };
  }
  const casesByNode: Record<string, TestCase[]> = {};
  for (const [nodeName, rawCases] of Object.entries(top.nodes as Record<string, unknown>)) {
    if (!nodeName.trim()) {
      addSuiteIssue(issues, "invalid-node-name", "node names in tests.nodes must be non-empty");
      continue;
    }
    if (!Array.isArray(rawCases)) {
      addSuiteIssue(issues, "invalid-tests", `nodes.${nodeName} must be an array of test cases`);
      continue;
    }
    const cases: TestCase[] = [];
    const seenNames = new Set<string>();
    rawCases.forEach((rawCase, index) => {
      const parsed = parseTestCase(rawCase, `nodes.${nodeName}[${index}]`, index, issues);
      if (!parsed) return;
      if (seenNames.has(parsed.name)) {
        addSuiteIssue(issues, "duplicate-test-name", `nodes.${nodeName} has duplicate case name '${parsed.name}'`);
        return;
      }
      seenNames.add(parsed.name);
      cases.push(parsed);
    });
    casesByNode[nodeName] = cases;
  }
  return { casesByNode, issues };
}

export function validateTestCasePins(
  testCase: TestCase,
  definition: NodeDefinition,
  suiteIssues: NodeIssue[],
): void {
  const inputNames = definition.inputs.map((pin) => pin.name);
  const outputNames = definition.outputs.map((pin) => pin.name);
  const context = `case '${testCase.name}'`;
  const unknownInputs = Object.keys(testCase.inputs).filter((name) => !inputNames.includes(name));
  if (unknownInputs.length > 0) {
    addSuiteIssue(
      suiteIssues,
      "unknown-test-input",
      `${context} has unknown input(s): ${unknownInputs.sort().join(", ")}`,
    );
  }
  const missingInputs = inputNames.filter((name) => !(name in testCase.inputs));
  if (missingInputs.length > 0) {
    addSuiteIssue(
      suiteIssues,
      "missing-test-input",
      `${context} is missing input(s): ${missingInputs.join(", ")}`,
    );
  }
  if (testCase.outputs) {
    const unknownOutputs = Object.keys(testCase.outputs).filter((name) => !outputNames.includes(name));
    if (unknownOutputs.length > 0) {
      addSuiteIssue(
        suiteIssues,
        "unknown-test-output",
        `${context} has unknown output(s): ${unknownOutputs.sort().join(", ")}`,
      );
    }
    const missingOutputs = outputNames.filter((name) => !(name in testCase.outputs!));
    if (missingOutputs.length > 0) {
      addSuiteIssue(
        suiteIssues,
        "missing-test-output",
        `${context} is missing output(s): ${missingOutputs.join(", ")}`,
      );
    }
  }
  if (testCase.error && !definition.error) {
    addSuiteIssue(
      suiteIssues,
      "test-error-without-error-pin",
      `${context} expects an error-pin failure, but the node declares no error output`,
    );
  }
}

export function indexTestSuites(
  testsPath: string,
  directory: string,
  rawText: string,
  catalogNodes: NodeDefinition[],
  fileIssues: CatalogIssue[],
): NodeTestSuite[] {
  const parsed = parseTestsDocument(rawText);
  for (const issue of parsed.issues) {
    addFileIssue(fileIssues, testsPath, directory, `${issue.code}: ${issue.message}`);
  }
  const nodeMap = new Map(catalogNodes.map((node) => [node.name, node]));
  const suites: NodeTestSuite[] = [];
  for (const [nodeName, cases] of Object.entries(parsed.casesByNode)) {
    const issues: NodeIssue[] = [];
    const definition = nodeMap.get(nodeName);
    if (!definition) {
      const message = `tests reference unknown node '${nodeName}' (not defined in the sibling ${".saber"} catalog)`;
      addFileIssue(fileIssues, testsPath, directory, message);
      addSuiteIssue(issues, "unknown-test-node", message);
    } else {
      for (const testCase of cases) validateTestCasePins(testCase, definition, issues);
    }
    suites.push({
      catalogPath: siblingCatalogPath(testsPath),
      testsPath,
      directory,
      nodeName,
      cases,
      issues,
    });
  }
  return suites;
}

export function siblingCatalogPath(testsPath: string): string {
  const index = testsPath.lastIndexOf("/");
  return index === -1 ? ".saber" : `${testsPath.slice(0, index)}/.saber`;
}

export function testsPathForCatalog(catalogPath: string): string {
  const index = catalogPath.lastIndexOf("/");
  return index === -1 ? TESTS_FILE : `${catalogPath.slice(0, index)}/${TESTS_FILE}`;
}

function cleanRaise(raises: RaiseExpectation): Record<string, unknown> | string {
  const type = raises.type?.trim() ?? "";
  const messageContains = raises.messageContains?.trim() ?? "";
  if (!type && !messageContains) return "";
  if (!messageContains) return type;
  return {
    ...(type ? { type } : {}),
    ...(messageContains ? { messageContains } : {}),
  };
}

function cleanError(error: ErrorExpectation): Record<string, unknown> | string {
  const messageContains = error.messageContains?.trim() ?? "";
  return messageContains ? { messageContains } : {};
}

export function cleanTestCase(testCase: TestCase): Record<string, unknown> {
  const result: Record<string, unknown> = {
    name: testCase.name,
    inputs: testCase.inputs,
  };
  if (testCase.outputs) {
    result.outputs = testCase.outputs;
  } else if (testCase.raises) {
    result.raises = cleanRaise(testCase.raises);
  } else if (testCase.error) {
    result.error = cleanError(testCase.error);
  }
  return result;
}

export function updateTestsJson(
  existingText: string | null,
  nodeName: string,
  cases: TestCase[],
): string {
  let document: Record<string, unknown> = { nodes: {} };
  if (existingText !== null && existingText.trim().length > 0) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(existingText);
    } catch (error) {
      throw new Error(
        `Existing .tests is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new Error("Existing .tests must be a JSON object.");
    }
    document = { ...(parsed as Record<string, unknown>) };
  }
  const existingNodes = document.nodes;
  const nodes: Record<string, unknown> =
    existingNodes && typeof existingNodes === "object" && !Array.isArray(existingNodes)
      ? { ...(existingNodes as Record<string, unknown>) }
      : {};
  if (cases.length === 0) {
    delete nodes[nodeName];
  } else {
    nodes[nodeName] = cases.map(cleanTestCase);
  }
  return JSON.stringify({ ...document, nodes }, null, 2) + "\n";
}

export function testSuiteKey(catalogPath: string, nodeName: string): string {
  return `${catalogPath}\u0000${nodeName}`;
}

export function findTestSuite(
  project: ProjectModel,
  definition: NodeDefinition,
): NodeTestSuite | null {
  if (!definition.catalogPath) return null;
  return (
    project.testSuites.find(
      (suite) =>
        suite.catalogPath === definition.catalogPath && suite.nodeName === definition.name,
    ) ?? null
  );
}

export function ensureTestsNodeEntry(existingText: string | null, nodeName: string): string {
  let document: Record<string, unknown> = { nodes: {} };
  if (existingText !== null && existingText.trim().length > 0) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(existingText);
    } catch (error) {
      throw new Error(
        `Existing .tests is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new Error("Existing .tests must be a JSON object.");
    }
    document = { ...(parsed as Record<string, unknown>) };
  }
  const rawNodes = document.nodes;
  if (rawNodes !== undefined && (!rawNodes || typeof rawNodes !== "object" || Array.isArray(rawNodes))) {
    throw new Error("Existing .tests nodes must be an object.");
  }
  const nodes: Record<string, unknown> = rawNodes
    ? { ...(rawNodes as Record<string, unknown>) }
    : {};
  if (!(nodeName in nodes)) {
    nodes[nodeName] = [];
  }
  return JSON.stringify({ ...document, nodes }, null, 2) + "\n";
}
