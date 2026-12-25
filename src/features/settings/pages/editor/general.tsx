/**
 * Editor › General and its sub-pages, after IntelliJ IDEA / PyCharm 2025:
 * Auto Import, Appearance, Breadcrumbs, Code Completion, Code Folding, Editor
 * Tabs, Gutter Icons, Rich-Text Copy, Smart Keys, Sticky Lines; plus Code
 * Editing and Inlay Hints. Every option is read by `editor/core` or
 * `editor/lsp` through `platform/editorSettings`.
 */
import { MAX_CODE_INSIGHT_FILE_SIZE_MB } from "@/platform/editorSettings";
import { editorPage } from "./kit";

const P = "editor";

const WHEEL_ZOOM_LABEL = "Change font size with Ctrl/Command+Mouse Wheel";

const GENERAL = editorPage({
  id: "editor.general",
  title: "General",
  order: 20,
  projectScope: true,
  keywords: ["mouse", "scroll", "wrap", "trailing spaces", "save"],
  sections: [
    {
      title: "Markdown Images",
      items: [
        {
          t: "text",
          key: `${P}.general.markdownImageFolder`,
          label: "Image folder",
          hint: "Relative to the Markdown file.",
        },
        {
          t: "text",
          key: `${P}.general.markdownImageNamePattern`,
          label: "Image name pattern",
          hint: "For clipboard images: {timestamp} becomes YYYYMMDD-HHmmss. Source file names are preserved.",
        },
      ],
    },
    {
      title: "Mouse Control",
      items: [
        {
          t: "check",
          key: `${P}.general.wheelZoom`,
          label: WHEEL_ZOOM_LABEL,
          children: [
            {
              t: "radio",
              key: `${P}.general.wheelZoomScope`,
              label: WHEEL_ZOOM_LABEL,
              layout: "options-only",
              options: [
                { value: "active", label: "Active editor" },
                { value: "all", label: "All editors" },
              ],
            },
          ],
        },
        { t: "check", key: `${P}.general.dragAndDrop`, label: "Enable drag-and-drop functionality in editor" },
      ],
    },
    {
      title: "Soft Wraps",
      items: [
        {
          t: "check",
          key: `${P}.softWrap`,
          label: "Soft-wrap files",
          inline: {
            kind: "text",
            key: `${P}.general.softWrapFiles`,
            label: "File patterns",
            placeholder: "*.md; *.txt",
            hint: "Use ; to separate patterns. * matches every file.",
          },
          children: [
            { t: "check", key: `${P}.general.softWrapIndent`, label: "Use original line's indent for wrapped parts" },
          ],
        },
      ],
    },
    {
      title: "Virtual Space",
      items: [{ t: "check", key: `${P}.general.scrollPastEnd`, label: "Show virtual space at file bottom" }],
    },
    {
      title: "Scrolling",
      items: [
        {
          t: "radio",
          key: `${P}.general.caretScroll`,
          label: "When caret is moved",
          layout: "stacked",
          options: [
            { value: "center", label: "Prefer scrolling editor canvas to keep caret line centered" },
            { value: "minimize", label: "Prefer moving caret line to minimize editor scrolling" },
          ],
        },
      ],
    },
    {
      title: "Gutter",
      items: [
        {
          t: "check",
          key: `${P}.general.highlightModifiedLines`,
          label: "Highlight modified lines in the gutter",
          children: [
            {
              t: "check",
              key: `${P}.general.highlightModifiedLinesInScrollbar`,
              label: "Highlight modified lines in error stripe on the scrollbar",
            },
          ],
        },
      ],
    },
    {
      title: "Language Servers",
      items: [
        {
          t: "check",
          key: `${P}.languageServers`,
          label: "Mark errors and color names with language servers",
          hint: "A server starts when you open a file it understands and stops a few minutes after the last one closes.",
        },
      ],
    },
    {
      title: "Large Files",
      items: [
        {
          t: "number",
          key: `${P}.maxCodeInsightFileSizeMb`,
          label: "Maximum file size for code insight",
          min: 1,
          max: MAX_CODE_INSIGHT_FILE_SIZE_MB,
          unit: "MiB",
          hint: "Reopen files to apply the new limit.",
        },
      ],
    },
    {
      title: "Save Files",
      items: [
        {
          t: "check",
          key: "files.trimTrailingWhitespace",
          label: "Remove trailing spaces on:",
          inline: {
            kind: "select",
            key: `${P}.general.stripTrailingScope`,
            options: [
              { value: "modified", label: "Modified lines" },
              { value: "all", label: "All lines" },
            ],
          },
          children: [
            { t: "check", key: `${P}.general.keepTrailingOnCaretLine`, label: "Keep trailing spaces on caret line" },
          ],
        },
        {
          t: "check",
          key: `${P}.general.removeTrailingBlankLines`,
          label: "Remove trailing blank lines at the end of saved files",
        },
        { t: "check", key: "files.ensureFinalNewline", label: "Ensure every saved file ends with a line break" },
        {
          t: "check",
          key: `${P}.formatOnSave`,
          label: "Reformat code on save",
          hint: "Runs the language server's formatter before an explicit save (Actions on Save).",
        },
      ],
    },
  ],
});

export const GENERAL_PAGES = [GENERAL];
