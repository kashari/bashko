/** Images open in the image viewer; other binary and very large files in a read-only hex view. */
import { registerActions, type Action } from "@/platform/actions";
import { isErrorKind } from "@/platform/ipc";
import { basename } from "@/platform/project";
import { fileIconName, lazyComponent } from "@/ui";
import { registerEditorKind, registerFileEditorProvider, type EditorInput } from "@/workbench/contributions";
import { ImageViewer, toggleChessboard, toggleGrid, useImageViewers } from "./ImageViewer";
import { BINARY_KIND, IMAGE_KIND, binaryInput, imageInput, isImagePath, isSvgPath, wantsHexView } from "./fileKinds";

const title = (input: EditorInput) => basename(input.path ?? input.key);
const icon = (input: EditorInput) => fileIconName(title(input));

const isPoint = (arg: unknown): arg is { x: number; y: number } =>
  typeof arg === "object" &&
  arg !== null &&
  typeof (arg as { x?: unknown }).x === "number" &&
  typeof (arg as { y?: unknown }).y === "number";

/** The actions of the image viewer's toolbar and menu. */
function imageActions(): Action[] {
  const image = (id: string, title: string, run: (arg: unknown) => void, extra: Partial<Action>): Action => ({
    id,
    title,
    category: "Image",
    when: "imageViewerActive",
    keyWhen: "imageViewerFocus",
    run: ({ arg }) => run(arg),
    ...extra,
  });
  const active = () => useImageViewers.getState().active;
  return [
    image("image.zoomIn", "Zoom In", () => active()?.zoom(1), { icon: "zoom-in" }),
    image("image.zoomOut", "Zoom Out", () => active()?.zoom(-1), { icon: "zoom-out" }),
    image("image.actualSize", "Actual Size", () => active()?.actualSize(), { icon: "actual-size" }),
    image("image.fitToWindow", "Fit Zoom to Window", () => active()?.fit(), { icon: "maximize" }),
    image("image.copyImage", "Copy Image", () => active()?.copyImage(), { icon: "copy" }),
    image(
      "image.showColorPicker",
      "Show Color Picker",
      (arg) => active()?.showColorPicker(isPoint(arg) ? arg : undefined),
      {
        icon: "eyedropper",
      },
    ),
    image("image.toggleChessboard", "Show Chessboard", toggleChessboard, {
      icon: "chessboard",
      toggled: () => useImageViewers.getState().chessboard,
    }),
    image("image.toggleGrid", "Show Grid", toggleGrid, {
      icon: "grid",
      toggled: () => useImageViewers.getState().grid,
    }),
  ];
}

export function activate(): () => void {
  const disposers = [
    registerActions(imageActions()),
    registerEditorKind({
      kind: IMAGE_KIND,
      restorable: true,
      component: ImageViewer,
      title,
      icon,
    }),
    registerEditorKind({
      kind: BINARY_KIND,
      restorable: true,
      component: lazyComponent(() => import("./HexViewer").then((m) => m.HexViewer)),
      title,
      icon,
    }),
    registerFileEditorProvider({
      id: "viewers.image",
      order: 10,
      // SVG is text: it opens in the editor.
      matches: (path) => isImagePath(path) && !isSvgPath(path),
      resolve: imageInput,
    }),
    registerFileEditorProvider({
      id: "viewers.hex",
      order: 50,
      resolve: async (path, ctx) => {
        const found = await ctx.probe().catch((e: unknown) => {
          if (isErrorKind(e, "notFound")) return null;
          throw e;
        });
        return found && wantsHexView(found) ? binaryInput(path, found) : null;
      },
    }),
  ];
  return () => disposers.reverse().forEach((d) => d());
}
