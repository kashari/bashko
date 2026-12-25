import { afterEach, describe, expect, it, vi } from "vitest";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  archiveContainerPath,
  fileManagerName,
  fileManagerPath,
  openWithSystemApp,
  revealInFileManager,
  revealInFileManagerLabel,
  showInFileManagerLabel,
} from "./fileManager";
import { _resetI18nForTests } from "./i18n";
import { commands } from "./ipc";
import { usePlatform } from "./platformInfo";

vi.mock("@tauri-apps/plugin-opener", () => ({ openPath: vi.fn(), revealItemInDir: vi.fn() }));
vi.mock("./ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./ipc")>()),
  isTauri: () => true,
}));

const raw = String.raw;

afterEach(() => _resetI18nForTests());

describe("file manager labels", () => {
  it.each([
    ["macos", "Finder", "Reveal in Finder"],
    ["windows", "Explorer", "Show in Explorer"],
    ["linux", "Files", "Show in Files"],
    ["web", "Files", "Show in Files"],
  ])("names the %s file manager in submenus and project actions", (os, name, label) => {
    expect(fileManagerName(os)).toBe(name);
    expect(revealInFileManagerLabel(os)).toBe(label);
  });
});

describe("showInFileManagerLabel", () => {
  it("names the file manager of the platform instead of always Finder", () => {
    expect(showInFileManagerLabel("macos")).toBe("Show in Finder");
    expect(showInFileManagerLabel("windows")).toBe("Show in Explorer");
    expect(showInFileManagerLabel("linux")).toBe("Show in Files");
    expect(showInFileManagerLabel("web")).toBe("Show in Files");
  });
});

describe("revealInFileManager", () => {
  const platform = usePlatform.getState();
  afterEach(() => {
    usePlatform.setState(platform);
    vi.mocked(revealItemInDir).mockClear();
  });

  it("reveals the archive instead of a virtual library entry", async () => {
    usePlatform.setState({ os: "macos" });
    expect(await revealInFileManager("/m2/lib.jar!/p/C.class")).toBe(true);
    expect(revealItemInDir).toHaveBeenCalledExactlyOnceWith("/m2/lib.jar");
  });
});

describe("archiveContainerPath", () => {
  it("maps library entry paths to the real file or directory on disk", () => {
    expect(archiveContainerPath("/m2/lib.jar!/p/C.class")).toBe("/m2/lib.jar");
    expect(archiveContainerPath("/jdk/lib/src.zip!/java.base/java/lang/String.java")).toBe("/jdk/lib/src.zip");
    expect(archiveContainerPath("/libs/classes!/org/demo/Baz.class")).toBe("/libs/classes");
    expect(archiveContainerPath("/m2/lib.jar!")).toBe("/m2/lib.jar");
  });

  it("understands Windows separators and library document URIs", () => {
    expect(archiveContainerPath(raw`C:\m2\lib.jar!\p\C.class`)).toBe(raw`C:\m2\lib.jar`);
    expect(archiveContainerPath("jar:file:///m2/my%20lib.jar!/org/x/Y.java")).toBe("/m2/my lib.jar");
    expect(
      archiveContainerPath(
        "jdt://contents/java.base/java.lang/String.class?=demo/%5C/jdk%5C/lib%5C/jrt-fs.jar%60java.base=x",
      ),
    ).toBe("/jdk/lib/src.zip");
  });

  it("leaves ordinary paths and unrelated URI schemes alone", () => {
    expect(archiveContainerPath("/p/src/A.java")).toBeNull();
    expect(archiveContainerPath("/p/my!folder/A.java")).toBeNull();
    expect(archiveContainerPath("untitled:Untitled-1")).toBeNull();
  });
});

describe("openWithSystemApp", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("reports a refused launch so the caller can fall back", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.spyOn(commands, "fsOpenWithSystem").mockResolvedValue({
      status: "error",
      error: { kind: "invalid", message: "outside the project" } as never,
    });
    expect(await openWithSystemApp("/Users/me/a.xyz")).toBe(false);
  });
});

describe("fileManagerPath", () => {
  it("converts verbatim UNC paths to the form Windows Shell accepts", () => {
    expect(
      fileManagerPath(raw`\\?\UNC\192.168.10.9\nas\apps\ignis\vaults\我的知识库\111health工作\生产日志分析`, "windows"),
    ).toBe(raw`\\192.168.10.9\nas\apps\ignis\vaults\我的知识库\111health工作\生产日志分析`);
    expect(
      fileManagerPath("//?/UNC/192.168.10.9/nas/apps/ignis/vaults/我的知识库/111health工作/生产日志分析", "windows"),
    ).toBe(raw`\\192.168.10.9\nas\apps\ignis\vaults\我的知识库\111health工作\生产日志分析`);
    expect(fileManagerPath(raw`\\?\unc\server\share`, "windows")).toBe(raw`\\server\share`);
  });

  it("converts the UI's slash-separated Windows paths to native paths", () => {
    expect(fileManagerPath("//server/share/my notes", "windows")).toBe(raw`\\server\share\my notes`);
    expect(fileManagerPath("C:/work/my project", "windows")).toBe(raw`C:\work\my project`);
    expect(fileManagerPath(raw`\\?\C:\work\my project`, "windows")).toBe(raw`C:\work\my project`);
    expect(fileManagerPath("//?/C:/work/my project", "windows")).toBe(raw`C:\work\my project`);
  });

  it("leaves native Windows paths and non-Windows paths alone", () => {
    expect(fileManagerPath(raw`\\server\share\my notes`, "windows")).toBe(raw`\\server\share\my notes`);
    expect(fileManagerPath("/home/me/my notes", "linux")).toBe("/home/me/my notes");
    expect(fileManagerPath("/Users/me/my notes", "macos")).toBe("/Users/me/my notes");
  });

  it("keeps a ! in a real file name", () => {
    expect(fileManagerPath("/Users/me/app/odd!name.txt", "macos")).toBe("/Users/me/app/odd!name.txt");
    expect(fileManagerPath("/Users/me/app/notes.jar.txt", "macos")).toBe("/Users/me/app/notes.jar.txt");
    expect(fileManagerPath("/Users/me/app/x.jar!/dir/y!z", "macos")).toBe("/Users/me/app/x.jar");
  });
});
