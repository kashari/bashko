import { auxiliaryWindow } from "./platform/auxWindow";
import { installCommonWindowBoot } from "./windowBoot";

await installCommonWindowBoot();

// The Settings, diff, clone and detached editor windows load only what they need.
const aux = auxiliaryWindow();

if (aux) {
  const { bootAuxiliaryWindow } = await import("./auxiliaryBoot");
  await bootAuxiliaryWindow(aux);
} else {
  const { bootWorkbenchWindow } = await import("./workbenchBoot");
  await bootWorkbenchWindow();
}
