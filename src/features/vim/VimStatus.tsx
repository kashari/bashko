/** IdeaVim's status bar widget: the current mode, and a menu to toggle Vim and reach its settings. */
import { useRef, useState } from "react";
import { BarButton, Menu } from "@/ui";
import { modeLabel, useVimMode } from "./mode";
import { setVimEnabled, useVimSettings } from "./settings";
import styles from "./Vim.module.css";

export function VimStatus() {
  const enabled = useVimSettings((s) => s.enabled);
  const mode = useVimMode();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLButtonElement>(null);
  if (!enabled) return null;
  return (
    <>
      <BarButton
        ref={ref}
        mono
        className={styles.status}
        data-mode={mode.mode}
        tooltip="Vim mode"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        {modeLabel(mode)}
      </BarButton>
      <Menu
        open={open}
        onClose={() => setOpen(false)}
        anchor={ref}
        placement="top-end"
        aria-label="Vim"
        items={[
          { id: "enabled", label: "Enabled", checked: true, run: () => setVimEnabled(false) },
          { kind: "separator" },
          { kind: "action", action: "vim.reloadRc", label: "Reload .ideavimrc" },
          { kind: "action", action: "vim.actionList", label: "Action List…" },
          { kind: "action", action: "vim.settings", label: "Settings…" },
        ]}
      />
    </>
  );
}
