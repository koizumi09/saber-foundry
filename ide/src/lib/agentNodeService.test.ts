import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./tauri", () => ({
  createOpenCodeSession: vi.fn(),
  openExternalUrl: vi.fn(),
  testOpenCodeConnection: vi.fn(),
}));

vi.mock("./scaffoldService", () => ({
  readOptionalFile: vi.fn(),
  writeScaffoldFiles: vi.fn(),
}));

vi.mock("./agentNode", () => ({
  agentEditablePaths: vi.fn(() => ["scripts/add.py", "scripts/.tests"]),
  agentSessionTitle: vi.fn((name: string) => `Saber · create node ${name}`),
  composeAgentPrompt: vi.fn(() => "prompt"),
  prepareAgentNode: vi.fn(() => prepared),
}));

import { createAgentNode } from "./agentNodeService";
import {
  createOpenCodeSession,
  openExternalUrl,
  testOpenCodeConnection,
} from "./tauri";
import type { AgentNodeInput } from "./agentNode";
import type { OpenCodeConnection, ProjectModel } from "./types";

const prepared = {
  nodeName: "add",
  directory: "scripts",
  scriptPath: "scripts/add.py",
  catalogPath: "scripts/.saber",
  fragmentPath: null as string | null,
  fragmentContent: null as string | null,
  testsPath: "scripts/.tests",
  testsContent: "{}",
  scriptContent: "",
  metadata: {},
  catalogContent: "{}",
};

const project: ProjectModel = {
  root: "/project",
  entries: [],
  nodes: [],
  builtins: [],
  catalogIssues: [],
  graphFiles: [],
  testSuites: [],
};

const connection: OpenCodeConnection = {
  executable: "opencode",
  serverUrl: "",
  password: "",
};

function input(autonomous: boolean): AgentNodeInput {
  return {
    mode: "expanded",
    contract: {
      name: "add",
      language: "python",
      scriptFile: "add.py",
      languageVersion: "3.14",
      execIn: 1,
      execOut: 1,
      inputs: [],
      outputs: [],
      errorEnabled: false,
      errorName: "error",
      errorType: "string",
    },
    prompt: "Build add",
    autonomous,
  };
}

const session = {
  sessionId: "ses_test",
  title: "Saber · create node add",
  serverUrl: "http://127.0.0.1:49374/?session=ses_test#pair=abc",
  frontendUrl: "http://127.0.0.1:49374/?session=ses_test#pair=abc",
  promptSubmitted: true,
};

describe("createAgentNode", () => {
  beforeEach(() => {
    vi.mocked(testOpenCodeConnection).mockReset().mockResolvedValue({
      ok: true,
      version: "2.0.0",
      serverUrl: "http://127.0.0.1:49374",
      message: null,
    });
    vi.mocked(createOpenCodeSession).mockReset().mockResolvedValue(session);
    vi.mocked(openExternalUrl).mockReset().mockResolvedValue(undefined);
  });

  it("opens the authenticated session deep link for interactive builds", async () => {
    const result = await createAgentNode(project, "scripts", input(false), connection);
    expect(result.session).toEqual(session);
    expect(result.autonomous).toBe(false);
    expect(openExternalUrl).toHaveBeenCalledWith(session.frontendUrl);
  });

  it("does not open a browser for autonomous builds", async () => {
    const result = await createAgentNode(project, "scripts", input(true), connection);
    expect(result.session).toEqual(session);
    expect(result.autonomous).toBe(true);
    expect(openExternalUrl).not.toHaveBeenCalled();
  });

  it("returns scaffold details when session creation fails", async () => {
    vi.mocked(createOpenCodeSession).mockRejectedValue(new Error("no session"));
    const result = await createAgentNode(project, "scripts", input(false), connection);
    expect(result.session).toBeNull();
    expect(result.sessionError).toContain("no session");
    expect(openExternalUrl).not.toHaveBeenCalled();
  });
});
