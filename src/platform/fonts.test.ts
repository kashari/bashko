import { afterEach, describe, expect, it, vi } from "vitest";
import { monoFontFamily, quoteFontFamily, resolveMonoFont, uiFontFamily } from "./fonts";

const BASE = "var(--font-mono)";

describe("monoFontFamily", () => {
  it.each([
    // #26: the default family names the bundled face, so it renders without a system install.
    // #2305: the installed family comes first, so its hinted outlines render like IDEA's.
    ["JetBrains Mono", "", `"JetBrains Mono", "JetBrains Mono Variable", ${BASE}`],
    ["", "", `"JetBrains Mono", "JetBrains Mono Variable", ${BASE}`],
    [undefined, "", `"JetBrains Mono", "JetBrains Mono Variable", ${BASE}`],
    ["JetBrains Mono", "PingFang SC", `"JetBrains Mono", "JetBrains Mono Variable", "PingFang SC", ${BASE}`],
    ["Geist", "", `"Geist", "Geist Variable", ${BASE}`],
    ["Fira Code", "Geist", `"Fira Code", "Geist", "Geist Variable", ${BASE}`],
    ["Geist", "JetBrains Mono", `"Geist", "Geist Variable", "JetBrains Mono", "JetBrains Mono Variable", ${BASE}`],
    ["geist", "jetbrains mono", `"Geist", "Geist Variable", "JetBrains Mono", "JetBrains Mono Variable", ${BASE}`],
    ["Fira Code", "", `"Fira Code", ${BASE}`],
    ['"Cascadia Code"', " Microsoft YaHei ", `"Cascadia Code", "Microsoft YaHei", ${BASE}`],
  ])("%j + fallback %j", (family, fallback, expected) => {
    expect(monoFontFamily(family, fallback, BASE)).toBe(expected);
  });

  it("always ends with the bundled stack, so a missing family never reaches the system default", () => {
    expect(monoFontFamily("Not Installed", "", '"JetBrains Mono Variable", monospace')).toBe(
      '"Not Installed", "JetBrains Mono Variable", monospace',
    );
  });
});

it("escapes CSS special characters without turning a family into a list", () => {
  expect(quoteFontFamily('A"B\\C,D')).toBe('"A\\22 B\\5c C,D"');
  expect(quoteFontFamily("A\nB")).toBe('"A\\a B"');
  expect(uiFontFamily("JetBrains Mono")).toContain('"JetBrains Mono Variable"');
  expect(uiFontFamily("Geist")).toContain('"Geist Variable"');
});

describe("uiFontFamily", () => {
  it.each([
    ["Geist", "", '"Geist", "Geist Variable", var(--ui-platform-fonts, var(--ui-system-fonts))'],
    [
      "JetBrains Mono",
      "",
      '"JetBrains Mono", "JetBrains Mono Variable", var(--ui-platform-fonts, var(--ui-system-fonts))',
    ],
    [' "PingFang SC" ', "", '"PingFang SC", var(--ui-platform-fonts, var(--ui-system-fonts))'],
    ["Geist", "思源黑体", '"Geist", "Geist Variable", "思源黑体", var(--ui-platform-fonts, var(--ui-system-fonts))'],
    ["Geist", " ", '"Geist", "Geist Variable", var(--ui-platform-fonts, var(--ui-system-fonts))'],
  ])("%j + %j", (family, fallback, expected) => {
    expect(uiFontFamily(family, fallback)).toBe(expected);
  });
});

describe("resolveMonoFont", () => {
  const terminal = {
    useEditorFont: true,
    fontFamily: "JetBrains Mono",
    fallbackFontFamily: "",
    fontSize: 13,
  };
  const editor = {
    fontFamily: "Fira Code",
    fallbackFont: "PingFang SC",
    fontSize: 16,
  };

  it("follows Editor › Font while Use editor font is on", () => {
    expect(resolveMonoFont(terminal, editor, BASE)).toEqual({
      family: `"Fira Code", "PingFang SC", ${BASE}`,
      size: 16,
    });
  });

  it("uses the terminal's own family, fallback and size when it is off", () => {
    expect(
      resolveMonoFont(
        {
          ...terminal,
          useEditorFont: false,
          fontFamily: "Hack",
          fallbackFontFamily: "Maple Mono NF CN",
          fontSize: 14,
        },
        editor,
        BASE,
      ),
    ).toEqual({ family: `"Hack", "Maple Mono NF CN", ${BASE}`, size: 14 });
  });

  it("prefers the terminal's fallback over the editor's while following the editor font", () => {
    expect(resolveMonoFont({ ...terminal, fallbackFontFamily: "Maple Mono NF CN" }, editor, BASE).family).toBe(
      `"Fira Code", "Maple Mono NF CN", ${BASE}`,
    );
  });

  it("falls back to the bundled family and 13px without settings", () => {
    expect(resolveMonoFont(undefined, undefined, BASE)).toEqual({
      family: `"JetBrains Mono", "JetBrains Mono Variable", ${BASE}`,
      size: 13,
    });
  });
});

describe("a chosen family that isn't installed", () => {
  afterEach(() => {
    vi.resetModules();
  });

  it("puts the bundled face before the fallback, so Latin text doesn't take the fallback's proportional letters", async () => {
    const fonts = await import("./fonts");
    // Before the native catalog loads nothing is known to be missing.
    expect(fonts.monoFontFamily("Fira Code", "PingFang SC", BASE)).toBe(`"Fira Code", "PingFang SC", ${BASE}`);
    fonts.noteInstalledFonts(["PingFang SC", "Menlo"]);
    expect(fonts.monoFontFamily("Fira Code", "PingFang SC", BASE)).toBe(
      `"Fira Code", "JetBrains Mono", "JetBrains Mono Variable", "PingFang SC", ${BASE}`,
    );
    // Installed, bundled and generic families keep the fallback right after them; so does no fallback.
    expect(fonts.monoFontFamily("menlo", "PingFang SC", BASE)).toBe(`"menlo", "PingFang SC", ${BASE}`);
    expect(fonts.monoFontFamily("Geist", "PingFang SC", BASE)).toBe(
      `"Geist", "Geist Variable", "PingFang SC", ${BASE}`,
    );
    expect(fonts.monoFontFamily("monospace", "PingFang SC", BASE)).toBe(`"monospace", "PingFang SC", ${BASE}`);
    expect(fonts.monoFontFamily("Fira Code", "", BASE)).toBe(`"Fira Code", ${BASE}`);
  });
});

describe("discovered Nerd Font fallbacks (#3723)", () => {
  afterEach(() => {
    vi.resetModules();
  });

  it("ranks full faces before their Mono variants, Propo last, without non-Nerd names", async () => {
    const fonts = await import("./fonts");
    expect(
      fonts.nerdFontFamilies([
        "Geist",
        "Maple Mono NF CN",
        "JetBrainsMono Nerd Font Mono",
        "CaskaydiaCove Nerd Font Propo",
        "JetBrainsMono Nerd Font",
        "Cascadia Code NF",
        "Symbols Nerd Font Mono",
      ]),
    ).toEqual([
      "Maple Mono NF CN",
      "JetBrainsMono Nerd Font",
      "Cascadia Code NF",
      "JetBrainsMono Nerd Font Mono",
      "Symbols Nerd Font Mono",
      "CaskaydiaCove Nerd Font Propo",
    ]);
    expect(fonts.nerdFontFamilies(["Geist", "Menlo", "NFsans"])).toEqual([]);
    expect(fonts.nerdFontFamilies(["Geist", "NF Sans Display"])).toEqual(["NF Sans Display"]);
  });

  it("feeds nerdFontFaces beyond the known list, deduped against it", async () => {
    const fonts = await import("./fonts");
    fonts.discoverNerdFonts(["Geist", "CaskaydiaCove Nerd Font", "Maple Mono NF CN", "JetBrainsMono Nerd Font Mono"]);
    const faces = fonts.nerdFontFaces();
    expect(faces.filter((face) => face.includes("CaskaydiaCove"))).toHaveLength(1);
    // Discovered faces join after every known one.
    expect(faces.indexOf('"Maple Mono NF CN"')).toBeGreaterThan(faces.indexOf('"CaskaydiaCove Nerd Font"'));
    expect(faces).toHaveLength(11);
  });

  it("uiIconFaces falls back to a discovered family, proportional faces first", async () => {
    const fonts = await import("./fonts");
    expect(fonts.uiIconFaces(["Geist", "Maple Mono NF CN", "Maple Mono NF Propo"])).toEqual(['"Maple Mono NF Propo"']);
    expect(fonts.uiIconFaces(["Geist", "Maple Mono NF CN"])).toEqual(['"Maple Mono NF CN"']);
    expect(fonts.uiIconFaces(["Geist", "Menlo"])).toEqual([]);
  });
});

describe("macOS user font resolver", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    vi.resetModules();
  });

  async function resolver(available: boolean | "symbols" | "connected", os = "macos") {
    vi.resetModules();
    const invoke = vi.fn();
    vi.doMock("@tauri-apps/api/core", () => ({ isTauri: () => true, invoke }));
    vi.doMock("./osInfo", () => ({ guessOs: () => os }));
    const canvases: HTMLCanvasElement[] = [];
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement) {
      const isConnected = () => this.isConnected;
      canvases.push(this);
      return {
        font: "",
        measureText(this: { font: string }, text: string) {
          const covered =
            available === true ||
            (available === "symbols" && text.includes("\uF418")) ||
            (available === "connected" && isConnected());
          return { width: covered && this.font.includes('"') ? 200 : 100 };
        },
      } as unknown as CanvasRenderingContext2D;
    });
    const registered: { family: string; descriptors: unknown }[] = [];
    vi.stubGlobal(
      "FontFace",
      class {
        constructor(
          public family: string,
          _bytes: ArrayBuffer,
          public descriptors: unknown,
        ) {
          registered.push(this);
        }
        load() {
          return Promise.resolve(this);
        }
      },
    );
    const load = vi.fn().mockResolvedValue([]);
    Object.defineProperty(document, "fonts", {
      configurable: true,
      value: { add: vi.fn(), delete: vi.fn(), load },
    });
    const header = new TextEncoder().encode(
      JSON.stringify([
        { weight: 400, style: "normal", offset: 0, length: 2 },
        { weight: 700, style: "normal", offset: 2, length: 2 },
        { weight: 400, style: "italic", offset: 4, length: 2 },
      ]),
    );
    const bundle = new Uint8Array(4 + header.length + 6);
    new DataView(bundle.buffer).setUint32(0, header.length, true);
    bundle.set(header, 4);
    invoke.mockResolvedValue(bundle.buffer);
    return {
      fonts: await import("./fonts"),
      invoke,
      registered,
      load,
      canvases,
    };
  }

  it("uses available local/system families without reading font data", async () => {
    const { fonts, invoke } = await resolver(true);
    expect(fonts.uiFontFamily("Menlo")).toBe('"Menlo", var(--ui-platform-fonts, var(--ui-system-fonts))');
    fonts.monoFontFamily("Maple Mono NF CN");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("detects user fonts that WKWebView exposes only to connected canvases without loading bytes", async () => {
    const { fonts, invoke, canvases } = await resolver("connected");
    expect(fonts.fontAvailable("Maple Mono NF CN")).toBe(true);
    expect(fonts.familyFaces("Maple Mono NF CN")).toEqual(['"Maple Mono NF CN"']);
    expect(fonts.familyFaces("JetBrainsMono Nerd Font Mono")).toEqual(['"JetBrainsMono Nerd Font Mono"']);
    expect(invoke).not.toHaveBeenCalled();
    expect(canvases.length).toBeGreaterThan(0);
    expect(canvases.every((canvas) => canvas.hidden && !canvas.isConnected)).toBe(true);
  });

  it("removes the probe when a font is unavailable or canvas measurement fails", async () => {
    const { fonts, canvases } = await resolver(false);
    expect(fonts.fontAvailable("Unavailable")).toBe(false);
    expect(canvases.every((canvas) => !canvas.isConnected)).toBe(true);
    const remove = vi.spyOn(HTMLCanvasElement.prototype, "remove");
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() => {
      throw new Error("Canvas unavailable");
    });
    expect(fonts.fontAvailable("Maple Mono NF CN")).toBe(true);
    expect(remove).toHaveBeenCalledOnce();
  });

  it("does not read a locally available symbol-only Nerd fallback", async () => {
    const { fonts, invoke } = await resolver("symbols");
    expect(fonts.familyFaces("Symbols Nerd Font Mono")).toEqual(['"Symbols Nerd Font Mono"']);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("loads only the first installed Nerd Font for UI icons, proportional faces first", async () => {
    const { fonts, invoke } = await resolver(false);
    const installed = ["Geist", "JetBrainsMono Nerd Font Mono", "jetbrainsmono nerd font propo"];
    expect(fonts.uiIconFaces(installed)).toEqual(['"Bashko User Font 0"', '"JetBrainsMono Nerd Font Propo"']);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("user_font_data", {
      family: "JetBrainsMono Nerd Font Propo",
    });
    expect(fonts.uiIconFaces(["Geist", "Menlo"])).toEqual([]);
  });

  it("never reads bundled webfonts even before their CSS faces load", async () => {
    const { fonts, invoke } = await resolver(false);
    fonts.monoFontFamily("Geist");
    fonts.monoFontFamily("JetBrains Mono");
    fonts.uiFontFamily("Geist Variable");
    fonts.monoFontFamily("JetBrains Mono Variable");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("does not read bundled faces or alter other platforms", async () => {
    const { fonts, invoke } = await resolver(false, "windows");
    fonts.monoFontFamily("Geist");
    fonts.monoFontFamily("JetBrains Mono");
    expect(fonts.uiFontFamily("User Font")).toBe('"User Font", var(--ui-platform-fonts, var(--ui-system-fonts))');
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("bundled mono face on Linux (#5770)", () => {
  afterEach(() => {
    vi.doUnmock("./osInfo");
    vi.resetModules();
    document.documentElement.style.removeProperty("--font-mono");
  });

  async function onLinux() {
    vi.resetModules();
    vi.doMock("./osInfo", () => ({ guessOs: () => "linux" }));
    return import("./fonts");
  }

  it("names only the bundled face until the system lists JetBrains Mono, as fontconfig may alias the name", async () => {
    const fonts = await onLinux();
    expect(fonts.monoFontFamily("JetBrains Mono", "", BASE)).toBe(`"JetBrains Mono Variable", ${BASE}`);
    fonts.installMonoStack();
    expect(document.documentElement.style.getPropertyValue("--font-mono")).toBe(
      '"JetBrains Mono Variable", ui-monospace, monospace',
    );

    fonts.noteInstalledFonts(["DejaVu Sans Mono", "JetBrains Mono"]);
    expect(fonts.monoFontFamily("JetBrains Mono", "", BASE)).toBe(
      `"JetBrains Mono", "JetBrains Mono Variable", ${BASE}`,
    );
    expect(document.documentElement.style.getPropertyValue("--font-mono")).toBe("");

    fonts.noteInstalledFonts(["DejaVu Sans Mono", "Noto Sans CJK SC"]);
    expect(fonts.monoFontFamily("", "", BASE)).toBe(`"JetBrains Mono Variable", ${BASE}`);
  });
});
