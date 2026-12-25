import { create } from "zustand";

export type ProjectViewPaneId = `plugin:${string}:${string}`;

export interface ProjectViewNativeNode {
  id: string;
  path: string;
  label: string;
  kind: "file" | "directory";
}

export type ProjectViewProjectionNode =
  | { kind: "existingNode"; id: string; parent?: string | null }
  | { kind: "virtualFolder"; id: string; label: string; icon?: string | null; parent?: string | null };

export interface ProjectViewPane {
  id: ProjectViewPaneId;
  title: string;
  weight: number;
  modifyChildren(
    parent: ProjectViewNativeNode,
    children: ProjectViewNativeNode[],
    settings: Readonly<Record<string, unknown>>,
    signal: AbortSignal,
  ): Promise<ProjectViewProjectionNode[] | null>;
}

export const useProjectViewPanes = create<{ panes: ReadonlyMap<ProjectViewPaneId, ProjectViewPane> }>(() => ({
  panes: new Map(),
}));

export const isPluginProjectViewPane = (id: string): id is ProjectViewPaneId => id.startsWith("plugin:");

export function projectViewPanes(panes = useProjectViewPanes.getState().panes): ProjectViewPane[] {
  return [...panes.values()].sort((a, b) => a.weight - b.weight || a.id.localeCompare(b.id));
}

interface ProjectViewPaneService {
  refresh(viewId: string, directory?: string | null): boolean;
  select(viewId: string, path: string, focus: boolean): boolean;
}

let paneService: ProjectViewPaneService | undefined;

export function provideProjectViewPaneService(service: ProjectViewPaneService): () => void {
  paneService = service;
  return () => {
    if (paneService === service) paneService = undefined;
  };
}

export function selectInProjectView(viewId: string, path: string, focus = true): boolean {
  return paneService?.select(viewId, path, focus) ?? false;
}
