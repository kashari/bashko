/** Parameters shared between the native menu bridge and the custom title bar menu. */
import { isDistractionFree } from "./distractionFree";
import { toolWindowsRestorable } from "./toolwindows/store";
import { isZenMode } from "./zenMode";

export function menuLabelParams(os: string) {
  return {
    os,
    distractionFree: isDistractionFree() ? "on" : "off",
    zenMode: isZenMode() ? "on" : "off",
    toolWindows: toolWindowsRestorable() ? "hidden" : "shown",
  };
}
