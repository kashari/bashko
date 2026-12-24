/** Images open in the image viewer; other binary and very large files in a read-only hex view. */
import { isErrorKind } from "@/platform/ipc";
import { basename } from "@/platform/project";
import { fileIconName, lazyComponent } from "@/ui";
import { registerEditorKind, registerFileEditorProvider, type EditorInput } from "@/workbench/contributions";
import { BINARY_KIND, IMAGE_KIND, binaryInput, imageInput, isImagePath, isSvgPath, wantsHexView } from "./fileKinds";

const title = (input: EditorInput) => basename(input.path ?? input.key);
const icon = (input: EditorInput) => fileIconName(title(input));

export function activate(): () => void {
  const disposers = [
    registerEditorKind({
      kind: IMAGE_KIND,
      restorable: true,
      component: lazyComponent(() => import("./ImageViewer").then((m) => m.ImageViewer)),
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
