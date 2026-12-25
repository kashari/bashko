/**
 * The open project's build model as the Maven / Gradle tool windows last loaded it, for the
 * features that follow the build (run, Project view) without loading it again.
 */
import { create } from "zustand";
import type { BuildModel } from "./ipc";

interface SharedBuildModel {
  /** Project the model belongs to. */
  root: string | null;
  model: BuildModel | null;
  /** Gradle tool window's "Offline" toggle. */
  gradleOffline: boolean;
  /** Maven tool window's "Offline" and "Skip Tests" toggles: they apply to every Maven run. */
  mavenOffline: boolean;
  mavenSkipTests: boolean;
}

export const useBuildModel = create<SharedBuildModel>(() => ({
  root: null,
  model: null,
  gradleOffline: false,
  mavenOffline: false,
  mavenSkipTests: false,
}));
