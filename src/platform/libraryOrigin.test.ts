import { afterEach, describe, expect, it, vi } from "vitest";
import { emitLocalIdeEvent } from "./ipc";
import { classFileBreakpointReason } from "./classFiles";
import {
  invalidateLibrarySourceOriginsForJar,
  isDecompiledLibraryStub,
  isJavaAnalyzerCachePath,
  isJavaAnalyzerStubCachePath,
  javaAnalyzerCacheFallbackPackage,
  materializedLibraryContainer,
  requestLibrarySourceOrigin,
  resetLibrarySourceOrigins,
  useLibrarySourceOrigins,
} from "./libraryOrigin";

afterEach(() => {
  resetLibrarySourceOrigins();
  vi.restoreAllMocks();
});

describe("java-analyzer cache paths and stub breakpoint guard", () => {
  const srcPath = "/Users/u/Library/Caches/java-analyzer/sources/src/0123456789abcdef/java/util/ArrayList.java";
  const stubPath = "/Users/u/Library/Caches/java-analyzer/sources/stubs/fedcba9876543210/org/demo/Bar.java";
  const siblingStub = "/Users/u/Library/Caches/java-analyzer/sources/stubs/fedcba9876543210/org/demo/Baz.java";

  it("detects default cache paths and extracts fallback package names", () => {
    expect(isJavaAnalyzerCachePath(srcPath)).toBe(true);
    expect(isJavaAnalyzerStubCachePath(srcPath)).toBe(false);
    expect(isJavaAnalyzerStubCachePath(stubPath)).toBe(true);
    expect(javaAnalyzerCacheFallbackPackage(srcPath)).toBe("java.util");
    expect(javaAnalyzerCacheFallbackPackage(stubPath)).toBe("org.demo");
    expect(isJavaAnalyzerCachePath("/workspace/src/Main.java")).toBe(false);
  });

  it("guards breakpoints on decompiled stubs and unlocks them once sources replace the stub in place", () => {
    // Before sourceOrigin arrives, a file under sources/stubs/ is conservatively guarded.
    expect(isDecompiledLibraryStub(stubPath)).toBe(true);
    expect(classFileBreakpointReason(stubPath)).toContain("decompiled stubs");

    // Once sourceOrigin reports decompiled: false (after attachSources replaced the stub in place),
    // the exact same cache path is allowed for breakpoints.
    useLibrarySourceOrigins.setState({
      byPath: {
        [stubPath]: {
          archive: "/m2/demo-1.0-sources.jar",
          entry: "org/demo/Bar.java",
          binaryArchive: "/m2/demo-1.0.jar",
          decompiled: false,
        },
      },
      version: 1,
    });
    expect(isDecompiledLibraryStub(stubPath)).toBe(false);
    expect(classFileBreakpointReason(stubPath)).toBeNull();
    expect(materializedLibraryContainer(stubPath)).toBe("demo-1.0.jar › org.demo");
  });

  it("invalidates all cached paths belonging to the same jar when sources are attached", () => {
    useLibrarySourceOrigins.setState({
      byPath: {
        [stubPath]: { archive: "/m2/demo-1.0.jar", entry: "org/demo/Bar.class", binaryArchive: null, decompiled: true },
        [siblingStub]: {
          archive: "/m2/demo-1.0.jar",
          entry: "org/demo/Baz.class",
          binaryArchive: null,
          decompiled: true,
        },
        [srcPath]: {
          archive: "/jdk/lib/src.zip",
          entry: "java.base/java/util/ArrayList.java",
          binaryArchive: "/jdk/lib/modules",
          decompiled: false,
        },
      },
      version: 1,
    });
    const others = invalidateLibrarySourceOriginsForJar("/m2/demo-1.0.jar", stubPath);
    expect(others).toEqual([siblingStub]);
    expect(useLibrarySourceOrigins.getState().byPath[stubPath]).toBeUndefined();
    expect(useLibrarySourceOrigins.getState().byPath[siblingStub]).toBeUndefined();
    expect(useLibrarySourceOrigins.getState().byPath[srcPath]).toBeDefined();
  });

  it("drops cached misses and decompiled entries when a language server becomes ready", async () => {
    await requestLibrarySourceOrigin(stubPath);
    useLibrarySourceOrigins.setState({
      byPath: {
        [stubPath]: { archive: "/m2/demo-1.0.jar", entry: "org/demo/Bar.class", binaryArchive: null, decompiled: true },
        [siblingStub]: null,
        [srcPath]: {
          archive: "/jdk/lib/src.zip",
          entry: "java.base/java/util/ArrayList.java",
          binaryArchive: "/jdk/lib/modules",
          decompiled: false,
        },
      },
      version: 1,
    });
    emitLocalIdeEvent({ type: "languageServer", server: 1, name: "java-analyzer", status: "ready", message: null });
    const state = useLibrarySourceOrigins.getState();
    expect(state.byPath[stubPath]).toBeUndefined();
    expect(state.byPath[siblingStub]).toBeUndefined();
    expect(state.byPath[srcPath]).toBeDefined();
    expect(state.version).toBe(2);
  });
});
