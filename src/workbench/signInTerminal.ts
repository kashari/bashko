/** The small terminal in the GitHub sign-in dialog, where `gh auth login` runs. Loaded when the dialog opens. */
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import type { EmbeddedTerminal, EmbeddedTerminalOptions } from "@/workbench/contributions";

export function createSignInTerminal(host: HTMLElement, options: EmbeddedTerminalOptions): EmbeddedTerminal {
  const style = getComputedStyle(host);
  const term = new Terminal({
    fontFamily: style.getPropertyValue("--font-mono").trim() || "monospace",
    fontSize: 13,
    scrollback: 1000,
    theme: {
      background: style.getPropertyValue("--bg-editor").trim() || undefined,
      foreground: style.getPropertyValue("--fg-editor").trim() || undefined,
      cursor: style.getPropertyValue("--fg-editor").trim() || undefined,
    },
  });
  const fitAddon = new FitAddon();
  term.loadAddon(fitAddon);
  term.onData(options.onData);
  term.onResize(({ cols, rows }) => options.onResize(cols, rows));
  term.open(host);
  if (options["aria-label"]) term.textarea?.setAttribute("aria-label", options["aria-label"]);
  const fit = () => {
    if (host.offsetWidth > 0) fitAddon.fit();
  };
  const observer = new ResizeObserver(fit);
  observer.observe(host);
  fit();
  return {
    write: (data) => term.write(data),
    clear: () => term.clear(),
    focus: () => term.focus(),
    fit,
    dispose() {
      observer.disconnect();
      term.dispose();
    },
  };
}
