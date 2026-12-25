// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { tick } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => {
  const outputHandlers: Array<(payload: { sessionId: string; data: string }) => void> = [];
  const exitHandlers: Array<
    (payload: { sessionId: string; exitCode: number | null; success: boolean }) => void
  > = [];
  const terminalInstances: Array<Record<string, unknown>> = [];
  return {
    outputHandlers,
    exitHandlers,
    terminalInstances,
    terminalOpen: vi.fn(),
    terminalWrite: vi.fn(),
    terminalResize: vi.fn(),
    terminalClose: vi.fn(),
    listenTerminalOutput: vi.fn(async (handler: (payload: { sessionId: string; data: string }) => void) => {
      outputHandlers.push(handler);
      return () => {};
    }),
    listenTerminalExit: vi.fn(
      async (
        handler: (payload: {
          sessionId: string;
          exitCode: number | null;
          success: boolean;
        }) => void,
      ) => {
        exitHandlers.push(handler);
        return () => {};
      },
    ),
  };
});

vi.mock("../lib/tauri", () => ({
  terminalOpen: (...args: unknown[]) => mocks.terminalOpen(...args),
  terminalWrite: (...args: unknown[]) => mocks.terminalWrite(...args),
  terminalResize: (...args: unknown[]) => mocks.terminalResize(...args),
  terminalClose: (...args: unknown[]) => mocks.terminalClose(...args),
  listenTerminalOutput: (...args: unknown[]) =>
    (mocks.listenTerminalOutput as (...a: unknown[]) => unknown)(...args),
  listenTerminalExit: (...args: unknown[]) =>
    (mocks.listenTerminalExit as (...a: unknown[]) => unknown)(...args),
}));

vi.mock("@xterm/xterm", () => ({
  Terminal: class MockTerminal {
    dataHandler: ((data: string) => void) | null = null;
    resizeHandler: ((size: { cols: number; rows: number }) => void) | null = null;
    writes: string[] = [];
    focused = false;
    disposed = false;
    constructor() {
      mocks.terminalInstances.push(this as unknown as Record<string, unknown>);
    }
    loadAddon() {}
    open() {}
    write(data: string) {
      this.writes.push(data);
    }
    onData(handler: (data: string) => void) {
      this.dataHandler = handler;
      return { dispose() {} };
    }
    onResize(handler: (size: { cols: number; rows: number }) => void) {
      this.resizeHandler = handler;
      return { dispose() {} };
    }
    focus() {
      this.focused = true;
    }
    dispose() {
      this.disposed = true;
    }
  },
}));

vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class MockFitAddon {
    fit() {}
  },
}));

import TerminalPanel from "./TerminalPanel.svelte";

beforeEach(() => {
  mocks.outputHandlers.length = 0;
  mocks.exitHandlers.length = 0;
  mocks.terminalInstances.length = 0;
  mocks.terminalOpen.mockReset();
  mocks.terminalWrite.mockReset();
  mocks.terminalResize.mockReset();
  mocks.terminalClose.mockReset();
  mocks.terminalWrite.mockResolvedValue(undefined);
  mocks.terminalResize.mockResolvedValue(undefined);
  mocks.terminalClose.mockResolvedValue(undefined);
  mocks.terminalOpen.mockImplementation(async (_root: string, _cols: number, _rows: number) => ({
    sessionId: `term-${mocks.terminalOpen.mock.calls.length}`,
    shell: "/bin/sh",
    cwd: "/project",
  }));
});

afterEach(() => cleanup());

describe("TerminalPanel", () => {
  it("runs a graph by visibly sending saber run once the shell is ready", async () => {
    const { component } = render(TerminalPanel, { root: "/project", open: false });
    await tick();
    await component.runGraph("/project", "graphs/hello.excalidraw");

    await waitFor(() =>
      expect(mocks.terminalOpen).toHaveBeenCalledWith("/project", 100, 30),
    );
    expect(await screen.findByText("Run hello")).toBeTruthy();
    expect(mocks.terminalWrite).not.toHaveBeenCalled();

    mocks.outputHandlers[0]({ sessionId: "term-1", data: "$ " });
    await waitFor(() =>
      expect(mocks.terminalWrite).toHaveBeenCalledWith(
        "term-1",
        "saber run graphs/hello.excalidraw\r",
      ),
    );
    expect(mocks.terminalInstances[0].writes).toContain("$ ");

    await component.runGraph("/project", "other flow.excalidraw");
    await waitFor(() => expect(mocks.terminalOpen).toHaveBeenCalledTimes(2));
    expect(await screen.findByText("Run other flow")).toBeTruthy();
    mocks.outputHandlers[0]({ sessionId: "term-2", data: "$ " });
    await waitFor(() =>
      expect(mocks.terminalWrite).toHaveBeenCalledWith(
        "term-2",
        'saber run "other flow.excalidraw"\r',
      ),
    );
    expect(mocks.terminalWrite).not.toHaveBeenCalledWith(
      "term-1",
      'saber run "other flow.excalidraw"\r',
    );
  });

  it("opens shells, shows exit state, and closes sessions", async () => {
    const { component } = render(TerminalPanel, { root: "/project", open: false });
    await component.openShell();
    expect(await screen.findByText("Terminal")).toBeTruthy();
    expect(mocks.terminalOpen).toHaveBeenCalledWith("/project", 100, 30);

    mocks.exitHandlers[0]({ sessionId: "term-1", exitCode: 3, success: false });
    expect(await screen.findByText("exited")).toBeTruthy();
    expect(
      (mocks.terminalInstances[0].writes as string[]).join(""),
    ).toContain("Process exited with code 3");

    await fireEvent.click(screen.getByRole("button", { name: "Close Terminal" }));
    await waitFor(() => expect(mocks.terminalClose).toHaveBeenCalledWith("term-1"));
    expect(screen.queryByText("Terminal")).toBeNull();
  });

  it("creates a new shell from the plus button", async () => {
    render(TerminalPanel, { root: "/project", open: true });
    await fireEvent.click(screen.getByRole("button", { name: "New terminal" }));
    expect(await screen.findByText("Terminal")).toBeTruthy();
    expect(mocks.terminalOpen).toHaveBeenCalledWith("/project", 100, 30);
  });
});
