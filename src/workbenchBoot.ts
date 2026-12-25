import { activateFeatures, featuresReady } from "./features";
import { queueEarlyKeys } from "./platform/earlyKeys";
import { isTauri } from "./platform/ipc";
import { installKeyboardDispatcher } from "./platform/keymap";
import { loadSettings, useProject } from "./platform/project";
import { holdSplash } from "./platform/splash";
import { logStartupAfterFirstPaint, markStartup } from "./platform/startupTiming";
import { releaseStartupSplash, startupLaunchHandlingWasInstalled, startupSplashHold } from "./platform/startupSplash";
import { mountWindowRoot } from "./windowBoot";
import { activateWorkbench } from "./workbench/activate";
import { Workbench } from "./workbench/Workbench";

async function initializeWorkbenchWindow() {
  markStartup("script");
  // Queue shortcuts from the moment the window starts until features are in.
  const earlyKeys = typeof window === "undefined" ? null : queueEarlyKeys();
  if (isTauri()) {
    try {
      if (!useProject.getState().settings) await loadSettings();
    } catch (error) {
      console.warn("cannot load startup settings", error);
    }
    markStartup("settings");
  }
  activateWorkbench();
  if (import.meta.env.DEV && !isTauri()) {
    const { registerDevSamples } = await import("./workbench/devSamples");
    registerDevSamples();
  }
  // Order matters: features (e.g. the terminal) install capture-phase key handlers
  // that must run before the global dispatcher.
  activateFeatures();
  // The splash stays up until the launch opens its project (or settles); app's
  // launch handling runs in a deferred feature after this hold is registered.
  holdSplash(startupSplashHold());
  void featuresReady().then(() => {
    // If launch handling never installed (e.g. a feature failed to load), don't strand the splash.
    if (!startupLaunchHandlingWasInstalled()) releaseStartupSplash();
  });
  const installDispatcher = () => {
    // Features (terminal, Vim) registered their key handlers during activation; install
    // the global dispatcher after them so their capture-phase handlers run first.
    installKeyboardDispatcher();
    earlyKeys?.release();
  };
  if (import.meta.env.DEV) {
    await featuresReady();
    installDispatcher();
    markStartup("features");
  } else {
    markStartup("features");
    void featuresReady().then(installDispatcher);
  }
  return Workbench;
}

export async function bootWorkbenchWindow(): Promise<void> {
  mountWindowRoot(await initializeWorkbenchWindow(), { prefetchLazy: true });
  logStartupAfterFirstPaint();
}
