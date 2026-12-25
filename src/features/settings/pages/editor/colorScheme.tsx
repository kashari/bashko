import { ATTRIBUTES, SCHEMES } from "@/platform/colorScheme";
import { lazyPage } from "../lazyPage";
import type { PageSpec } from "../spec";
import { SCHEME_SUBPAGES } from "./colorSchemeMeta";
import { editorPage, EditorSections, sectionLabels, type EditorSection } from "./kit";

const ALL_COLOR_SCHEME_PAGE_IDS = ["editor.colorScheme", ...SCHEME_SUBPAGES.map((p) => p.id)];
const LazyColorSchemePage = lazyPage(ALL_COLOR_SCHEME_PAGE_IDS, () =>
  import("./ColorSchemeBody").then((m) => m.ColorSchemePage),
);

function colorSchemePage(
  spec: Pick<PageSpec, "id" | "title" | "order" | "keywords">,
  scope: string,
  extraSections: EditorSection[] = [],
): PageSpec {
  const scopes = [scope];
  const labels = [
    "Scheme",
    ...ATTRIBUTES.filter((a) => a.path[0] === scope).map((a) => a.name),
    ...sectionLabels(extraSections),
  ];
  return {
    ...spec,
    group: "Editor",
    projectScope: false,
    dynamicLabels: () => labels,
    component: () => (
      <LazyColorSchemePage scopes={scopes}>
        {extraSections.length > 0 && <EditorSections sections={extraSections} />}
      </LazyColorSchemePage>
    ),
  };
}

const COLOR_SCHEME_PAGE = editorPage({
  id: "editor.colorScheme",
  title: "Color Scheme",
  order: 23,
  projectScope: false,
  keywords: [
    "colors",
    "syntax highlighting",
    "theme",
    "foreground",
    "background",
    "bold",
    "italic",
    ...SCHEMES.map((s) => s.name),
  ],
  sections: [
    {
      items: [
        {
          t: "custom" as const,
          label: "Scheme",
          keywords: SCHEMES.map((s) => s.name),
          component: () => <LazyColorSchemePage scopes={[]} landing />,
        },
      ],
    },
  ],
});

/** JetBrains layout: scopes and languages live in the settings tree under Color Scheme, one page each. */
export const COLOR_SCHEME_PAGES: PageSpec[] = [
  COLOR_SCHEME_PAGE,
  colorSchemePage(
    {
      id: "editor.colorScheme.general",
      title: "General",
      order: 1,
    },
    "General",
  ),
  colorSchemePage(
    {
      id: "editor.colorScheme.git",
      title: "Git",
      order: 5,
      keywords: ["git", "blame", "branch", "inline blame", "project view", "decoration"],
    },
    "Git",
  ),
];
