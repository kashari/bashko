/** Clear All for the output console that has the focus, whichever tool window or window it is in. */
import { registerAction } from "@/platform/actions";

interface ClearableConsole {
  element: HTMLElement;
  clear: () => void;
}

const consoles = new Set<ClearableConsole>();

const focusedConsole = () =>
  [...consoles].find(({ element }) => {
    const { activeElement } = element.ownerDocument;
    return element.ownerDocument.hasFocus() && !!activeElement && element.contains(activeElement);
  });

export function installClearConsoleAction(): () => void {
  return registerAction({
    id: "console.clearAll",
    title: "Clear All in Console",
    category: "Run",
    icon: "trash",
    keywords: ["clear console", "clear output"],
    enabled: () => !!focusedConsole(),
    run: () => focusedConsole()?.clear(),
  });
}
