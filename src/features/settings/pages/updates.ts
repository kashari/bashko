import type { PageSpec, SectionSpec } from "./spec";

/** The language servers and debuggers the IDE installed (`toolDownloads`, host settings). */
const LANGUAGE_SERVER_UPDATES: SectionSpec = {
  title: "Language Servers",
  options: [
    {
      kind: "toggle",
      key: "toolDownloads.autoCheckUpdates",
      label: "Check for language server updates",
      hint: "Once a day, for the language servers and debuggers OpenIDEA installed. Each new version is announced once.",
      children: [
        {
          kind: "toggle",
          key: "toolDownloads.autoDownloadUpdates",
          label: "Download updates automatically",
          hint: "OpenIDEA downloads release archives and installs them at the next startup. Update npm packages manually.",
        },
      ],
    },
  ],
};

/** System Settings › Updates: the language servers' only. Bashko has no updater of its own. */
export const UPDATES_PAGE: PageSpec = {
  id: "general.updates",
  title: "Updates",
  order: 3,
  keywords: ["update", "automatic", "language server", "LSP", "debugger", "download"],
  sections: [LANGUAGE_SERVER_UPDATES],
};
