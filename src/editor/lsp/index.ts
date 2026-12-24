import { EditorView, tooltips } from "@codemirror/view";
/**
 * LSP-backed editor features: completion, diagnostics, hover / quick docs,
 * parameter info, navigation, document highlights, intentions, rename,
 * formatting, inlay hints, inline completion and semantic highlighting. Everything is contributed
 * through `editor/api` as CodeMirror extensions plus actions; editor/core is
 * never imported.
 */
import { historyGroupExtension } from "./historyGroup";
import type { Extension } from "@codemirror/state";
import { registerEditorContribution, type EditorDocContext, type WorkingCopyResolver } from "@/editor/api";
import { registerEditorBanner, registerOverlay } from "@/workbench/contributions";
import { lspDoc, workingCopyTarget } from "./lsp";
import { hintExtension } from "./hint";
import { diagnosticsExtension, installDiagnosticsEvents } from "./diagnostics";
import { hoverExtension } from "./hover";
import { navigationExtension, workingCopyNavigation } from "./navigation";
import { semanticExtension } from "./semantic";
import { installAvailabilityEvents } from "./availability";
import { lspTheme } from "./theme";
import { syntaxErrorsExtension } from "./syntaxErrors";
import { LspPopups } from "./Popups";
import { prefetchMarkdown } from "./markdown";
import { outsideProjectBanner } from "./outsideProject";

export function lspExtensions(ctx: EditorDocContext): Extension[] {
  return [
    lspDoc.of(ctx),
    lspTheme,
    hintExtension(),
    diagnosticsExtension(),
    hoverExtension(),
    navigationExtension(),
    historyGroupExtension,
    semanticExtension(ctx),
    syntaxErrorsExtension(),
  ];
}

/**
 * A diff pane showing a file's open document: hover / quick docs, ⌘/Ctrl-click
 * navigation and semantic highlighting, so colours match the editor while
 * reviewing. Panes without a document (revisions) get
 * nothing from the semantic extension (`docOf` is null).
 */
export function diffLspExtensions(ctx: EditorDocContext): Extension[] {
  return [lspDoc.of(ctx), lspTheme, hintExtension(), hoverExtension(), navigationExtension(), semanticExtension(ctx)];
}

/** A pane showing a past revision: ⌘/Ctrl-click and the navigation actions continue in the working copy. */
export function revisionLspExtensions(target: WorkingCopyResolver): Extension[] {
  return [workingCopyTarget.of(target), workingCopyNavigation()];
}

/** Above the dialog (`--z-dialog`), as a popup opened from it. */
const findPreviewTooltipLayer = EditorView.theme({ ".cm-tooltip": { zIndex: "var(--z-popup)" } });

/**
 * The Find in Files dialog's source editor: quick docs on hover and ⌘/Ctrl-click to the
 * declaration, as in an editor tab. Its tooltips live under the body so the dialog doesn't clip them.
 */
function findPreviewLspExtensions(ctx: EditorDocContext): Extension {
  return [diffLspExtensions(ctx), tooltips({ parent: document.body }), findPreviewTooltipLayer];
}

/**
 * A window that shows diffs without editor tabs (Show Diff in New Window, comparisons): the
 * diff panes' language features (`diffLspExtensions`) and the popups their quick docs open.
 */
export function activateDiffLsp(): () => void {
  const disposers = [
    installAvailabilityEvents(),
    // These windows have no editor tabs, so only the diff panes get extensions.
    registerEditorContribution({
      id: "lsp",
      order: 50,
      extensions: () => [],
      diffExtensions: diffLspExtensions,
    }),
    registerOverlay({ id: "editor-lsp.popups", component: LspPopups }),
  ];
  return () => disposers.reverse().forEach((d) => d());
}

export function activate(): () => void {
  const disposers = [
    installDiagnosticsEvents(),
    installAvailabilityEvents(),
    registerEditorContribution({
      id: "lsp",
      order: 50,
      extensions: lspExtensions,
      diffExtensions: diffLspExtensions,
      revisionExtensions: revisionLspExtensions,
      findPreviewExtensions: findPreviewLspExtensions,
    }),
    registerOverlay({ id: "editor-lsp.popups", component: LspPopups }),
    registerEditorBanner(outsideProjectBanner),
  ];
  prefetchMarkdown();
  return () => disposers.reverse().forEach((d) => d());
}
