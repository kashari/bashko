import { describe, expect, it } from "vitest";
import type { ClassInheritance, OutlineItem } from "@/platform/ipc";
import { inheritanceIndex, subclassMap } from "./inheritanceGraph";
import { classAt, classItem, pythonDescendants, pythonHierarchy, pythonImplementationTargets } from "./pythonHierarchy";

const cls = (path: string, line: number, name: string, bases: string[] = []): ClassInheritance => ({
  path,
  line,
  col: 6,
  name,
  bases,
});

// `from .animal import Base` in dog.py: two modules declare a `Base`, the import picks one.
const GRAPH = [
  cls("/p/animal.py", 0, "Base"),
  cls("/p/other.py", 0, "Base"),
  cls("/p/living.py", 0, "Living"),
  cls("/p/dog.py", 2, "Dog", ["Base"]),
  cls("/p/puppy.py", 4, "Puppy", ["Dog"]),
];
const FILES: Record<string, string[]> = {
  "/p/dog.py": ["from .animal import Base", "", "class Dog(Base):", "    def bark(self):\n", "        pass\n"],
};

const hierarchy = pythonHierarchy(GRAPH, {
  readFiles: async (paths) => new Map(paths.map((p) => [p, FILES[p] ?? null])),
  // `.animal` names the animal module, as the backend's module resolver would.
  moduleFile: async (module) => (module === ".animal" ? "/p/animal.py" : null),
});

const item = (name: string, kind: OutlineItem["kind"], start: number, end: number, children: OutlineItem[] = []) => ({
  name,
  detail: null,
  kind,
  range: { start: { line: start, col: 0 }, end: { line: end, col: 1 } },
  selection_range: { start: { line: start, col: 6 }, end: { line: start, col: 6 + name.length } },
  children,
});

const OUTLINES: Record<string, OutlineItem[]> = {
  "/p/dog.py": [item("Dog", "class", 2, 6, [item("bark", "method", 3, 4)])],
  "/p/animal.py": [item("Base", "class", 0, 5, [item("bark", "method", 1, 2), item("eat", "method", 3, 4)])],
  "/p/living.py": [item("Living", "class", 0, 5, [item("age", "field", 1, 2)])],
  "/p/puppy.py": [item("Puppy", "class", 4, 9, [item("bark", "method", 5, 6), item("wag", "method", 7, 8)])],
};
const outlineOf = async (path: string) => OUTLINES[path] ?? [];

describe("Python inheritance graph helpers", () => {
  it("lists every descendant level by level", async () => {
    const base = classAt(hierarchy, "/p/animal.py", { line: 0, col: 6 })!;
    expect((await pythonDescendants(hierarchy, base)).map((c) => c.name)).toEqual(["Dog", "Puppy"]);
  });

  it("shapes graph classes as hierarchy items at their name", () => {
    const dog = classAt(hierarchy, "/p/dog.py", { line: 2, col: 6 })!;
    expect(classItem(dog)).toMatchObject({
      name: "Dog",
      kind: "class",
      path: "/p/dog.py",
      selectionRange: { start: { line: 2, col: 6 }, end: { line: 2, col: 9 } },
    });
  });
});

describe("Python Go to Implementation", () => {
  it("targets every descendant class of the class at the caret", async () => {
    const targets = await pythonImplementationTargets(hierarchy, "/p/dog.py", { line: 2, col: 6 }, outlineOf);
    expect(targets.map((l) => `${l.path}:${l.range.start.line}`)).toEqual(["/p/puppy.py:4"]);
  });

  it("targets the overriding methods of a method at the caret", async () => {
    const targets = await pythonImplementationTargets(hierarchy, "/p/dog.py", { line: 3, col: 8 }, outlineOf);
    expect(targets.map((l) => `${l.path}:${l.range.start.line}`)).toEqual(["/p/puppy.py:5"]);
  });

  it("keeps the server's answer useful when the project graph knows nothing", async () => {
    // The graph's own answer: a class without descendants has no implementation.
    const targets = await pythonImplementationTargets(hierarchy, "/p/puppy.py", { line: 4, col: 6 }, outlineOf);
    expect(targets).toEqual([]);
  });
});

describe("the project's subclass map", () => {
  it("reads the deciding imports in one batch and checks for re-exported names", async () => {
    const graph = [
      cls("/p/a.py", 0, "Base"),
      cls("/p/b.py", 0, "Base"),
      cls("/p/c.py", 0, "Child", ["Base"]),
      cls("/p/d.py", 0, "Model", ["BaseModel"]),
      cls("/p/e.py", 0, "Other", ["Base"]),
    ];
    const files: Record<string, string[]> = {
      "/p/c.py": ["from .a import Base"],
      "/p/d.py": ["from pydantic import BaseModel"],
      "/p/e.py": ["from .b import Base"],
    };
    const reads: string[][] = [];
    const lookups: string[] = [];
    const index = inheritanceIndex(graph, {
      readFiles: async (paths) => {
        reads.push([...paths]);
        return new Map(paths.map((p) => [p, files[p] ?? null]));
      },
      moduleFile: async (module) => {
        lookups.push(module);
        return module === ".a" ? "/p/a.py" : module === ".b" ? "/p/b.py" : null;
      },
    });
    const map = await subclassMap(index);
    expect(reads).toEqual([["/p/c.py", "/p/d.py", "/p/e.py"]]);
    // Even a name absent from the graph could be a re-export alias.
    expect(lookups.sort()).toEqual([".a", ".b", "pydantic"]);
    expect(map.get("/p/a.py:0:6")?.map((c) => c.name)).toEqual(["Child"]);
    expect(map.get("/p/b.py:0:6")?.map((c) => c.name)).toEqual(["Other"]);
  });
});
