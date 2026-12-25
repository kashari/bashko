/** The Git tool window: Log, Console, Worktrees. */
import { lazyComponent } from "@/ui";
import { registerToolWindow } from "@/workbench/contributions";

const component = lazyComponent<{ id: string }>(() => import("./GitLog").then((m) => m.GitToolWindow), {
  prefetch: true,
});
const headerContent = lazyComponent<{ id: string }>(() => import("./GitLog").then((m) => m.GitTabs));

export function registerVcsToolWindow(): () => void {
  return registerToolWindow({
    id: "git",
    title: "Git",
    icon: "toolwindow-git",
    anchor: "bottom",
    // Last of the bottom group, below Problems.
    order: 50,
    component,
    headerContent,
  });
}
