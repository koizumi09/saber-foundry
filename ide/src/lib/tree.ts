import type { CatalogIssue, FileEntry, NodeDefinition } from "./types";

export interface DirectoryTreeNode {
  type: "directory";
  name: string;
  relativePath: string;
  children: TreeChild[];
  nodes: NodeDefinition[];
  catalogIssues: CatalogIssue[];
}

export interface FileTreeNode {
  type: "file";
  name: string;
  relativePath: string;
}

export type TreeChild = DirectoryTreeNode | FileTreeNode;

function createDirectory(relativePath: string, name: string): DirectoryTreeNode {
  return {
    type: "directory",
    name,
    relativePath,
    children: [],
    nodes: [],
    catalogIssues: [],
  };
}

function ensureDirectory(
  root: DirectoryTreeNode,
  directories: Map<string, DirectoryTreeNode>,
  relativePath: string,
): DirectoryTreeNode {
  if (!relativePath) return root;
  const existing = directories.get(relativePath);
  if (existing) return existing;
  const index = relativePath.lastIndexOf("/");
  const parentPath = index === -1 ? "" : relativePath.slice(0, index);
  const name = index === -1 ? relativePath : relativePath.slice(index + 1);
  const parent = ensureDirectory(root, directories, parentPath);
  const directory = createDirectory(relativePath, name);
  directories.set(relativePath, directory);
  parent.children.push(directory);
  return directory;
}

export function buildFileTree(
  entries: FileEntry[],
  nodes: NodeDefinition[],
  catalogIssues: CatalogIssue[],
  projectName: string,
): DirectoryTreeNode {
  const root = createDirectory("", projectName);
  const directories = new Map<string, DirectoryTreeNode>([["", root]]);

  const sortedEntries = [...entries].sort((a, b) => a.relativePath.localeCompare(b.relativePath));
  for (const entry of sortedEntries) {
    if (entry.kind === "dir") {
      ensureDirectory(root, directories, entry.relativePath);
    } else {
      const parentPath =
        entry.relativePath.lastIndexOf("/") === -1
          ? ""
          : entry.relativePath.slice(0, entry.relativePath.lastIndexOf("/"));
      const parent = ensureDirectory(root, directories, parentPath);
      parent.children.push({
        type: "file",
        name: entry.name,
        relativePath: entry.relativePath,
      });
    }
  }

  for (const node of nodes) {
    const directory = ensureDirectory(root, directories, node.directory);
    directory.nodes.push(node);
  }
  for (const directory of directories.values()) {
    directory.nodes.sort((a, b) => a.name.localeCompare(b.name));
  }
  for (const issue of catalogIssues) {
    const directory = ensureDirectory(root, directories, issue.directory);
    directory.catalogIssues.push(issue);
  }

  const sortChildren = (directory: DirectoryTreeNode): void => {
    directory.children.sort((a, b) => {
      if (a.type !== b.type) return a.type === "directory" ? -1 : 1;
      return a.name.localeCompare(b.name);
    });
    for (const child of directory.children) {
      if (child.type === "directory") sortChildren(child);
    }
  };
  sortChildren(root);
  return root;
}

export type VisibleRow =
  | { type: "directory"; key: string; depth: number; node: DirectoryTreeNode; collapsed: boolean }
  | { type: "file"; key: string; depth: number; file: FileTreeNode }
  | { type: "label"; key: string; depth: number; text: string }
  | { type: "node"; key: string; depth: number; node: NodeDefinition; directory: string }
  | { type: "issue"; key: string; depth: number; issue: CatalogIssue };

export function flattenTree(
  root: DirectoryTreeNode,
  collapsedDirectories: Record<string, boolean>,
  includeRoot = true,
): VisibleRow[] {
  const rows: VisibleRow[] = [];

  const visitDirectory = (directory: DirectoryTreeNode, depth: number, showSelf: boolean) => {
    const directoryKey = directory.relativePath || "__root__";
    const collapsed = !!collapsedDirectories[directoryKey];
    if (showSelf) {
      rows.push({
        type: "directory",
        key: `dir:${directoryKey}`,
        depth,
        node: directory,
        collapsed,
      });
    }
    if (collapsed) return;
    const childDepth = showSelf ? depth + 1 : depth;

    for (const child of directory.children) {
      if (child.type === "directory") {
        visitDirectory(child, childDepth, true);
      } else {
        rows.push({
          type: "file",
          key: `file:${child.relativePath}`,
          depth: childDepth,
          file: child,
        });
      }
    }

    if (directory.nodes.length > 0) {
      rows.push({
        type: "label",
        key: `nodes-label:${directoryKey}`,
        depth: childDepth,
        text: `Nodes (${directory.nodes.length})`,
      });
      for (const node of directory.nodes) {
        rows.push({
          type: "node",
          key: `node:${node.catalogPath ?? ""}:${node.name}`,
          depth: childDepth + 1,
          node,
          directory: directory.relativePath,
        });
      }
    }

    for (const [index, issue] of directory.catalogIssues.entries()) {
      rows.push({
        type: "issue",
        key: `issue:${issue.catalogPath}:${index}`,
        depth: childDepth,
        issue,
      });
    }
  };

  visitDirectory(root, 0, includeRoot);
  return rows;
}
