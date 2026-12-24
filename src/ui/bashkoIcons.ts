/**
 * File and folder icons from Material Icon Theme (MIT): the common file types, project files and
 * folder names. Anything else gets the plain file or folder.
 */
import data from "./fileIcons.json";
import { registerExternalIcons, setFileIconTheme, type FileIconTheme } from "./icons";

const icons: Record<string, string> = data.icons;
const extensions: Record<string, string> = data.extensions;
const names: Record<string, string> = data.names;
const folders: Record<string, string> = data.folders;

const PREFIX = "ext:bashko/";
const own = (map: Record<string, string>, key: string) => (Object.hasOwn(map, key) ? map[key] : undefined);

/** The longest known extension wins: `types.d.ts` before `ts`. */
function byExtension(fileName: string): string | undefined {
  for (let dot = fileName.indexOf("."); dot >= 0; dot = fileName.indexOf(".", dot + 1)) {
    const icon = own(extensions, fileName.slice(dot + 1));
    if (icon) return icon;
  }
  return undefined;
}

export const bashkoFileIcons: FileIconTheme = {
  file(fileName) {
    const name = fileName.toLowerCase();
    return PREFIX + (own(names, name) ?? byExtension(name) ?? "file");
  },
  folder(folderName, expanded, _holdsOpenFile, _path, role) {
    const icon = own(folders, folderName.toLowerCase());
    // A folder with a role (test sources, resources…) keeps its role icon unless its name is known.
    if (!icon && role) return null;
    return `${PREFIX}${icon ?? "folder"}${expanded ? "-open" : ""}`;
  },
  fileIconsForCode: true,
};

export function installFileIcons(): void {
  registerExternalIcons(Object.entries(icons).map(([name, svg]) => [PREFIX + name, svg] as const));
  setFileIconTheme(bashkoFileIcons);
}
