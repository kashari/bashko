/**
 * Desktop shell integration: native menu bridge, multi-window, window title,
 * close / quit guards, About, Keymap Reference, logs and i18n wiring.
 */
import { registerOverlay, registerStatusItem } from "@/workbench/contributions";
import { AboutOverlay } from "./AboutDialog";
import { appActions } from "./appActions";
import { cliActions } from "./cliCommand";
import { installCloseGuard } from "./closeGuard";
import { InvalidateCachesOverlay, registerInvalidateCachesActions } from "./InvalidateCaches";
import { KeymapReferenceOverlay } from "./KeymapReference";
import { LightEditStatus } from "./LightEditStatus";
import { registerActions } from "@/platform/actions";
import { installMenuBridge } from "./menuBridge";
import { projectActions, registerPowerSaveBanner } from "./projectActions";
import { installWindowTitle } from "./title";
import { installHibernationGuard, installLaunchHandling, installLightEditAutoClose, windowActions } from "./windows";
import { WorkspaceDialogHost } from "./WorkspaceDialog";
import { installWindowGroups } from "@/platform/windowGroups";

export function activate(): () => void {
  const disposers = [
    registerActions([...appActions(), ...windowActions()]),
    registerActions(cliActions()),
    registerOverlay({ id: "app.about", component: AboutOverlay }),
    registerOverlay({ id: "app.keymapReference", component: KeymapReferenceOverlay }),
    registerOverlay({ id: "app.invalidateCaches", component: InvalidateCachesOverlay }),
    registerStatusItem({
      id: "app.lightEdit",
      align: "left",
      priority: 20,
      component: LightEditStatus,
      lightEdit: true,
    }),
    registerActions(projectActions()),
    registerPowerSaveBanner(),
    registerInvalidateCachesActions(),
    installMenuBridge(),
    installWindowTitle(),
    installCloseGuard(),
    installLaunchHandling(),
    installHibernationGuard(),
    installWindowGroups(),
    registerOverlay({ id: "app.workspace", component: WorkspaceDialogHost }),
    installLightEditAutoClose(),
  ];
  return () => disposers.reverse().forEach((d) => d());
}
