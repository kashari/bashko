/** The merge tab: every conflicted file of a repository, the editor for one of them, and the review at the end. */
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import type { ConflictFile, MergeOverview } from "@/bindings";
import { executeAction } from "@/platform/actions";
import { tx, useTxTemplate } from "@/platform/i18n";
import { call, commands } from "@/platform/ipc";
import { useProject } from "@/platform/project";
import { Button, Icon, List, Select, Spinner, SplitGroup, SplitHandle, SplitPanel, T, showContextMenu } from "@/ui";
import { fileIconName } from "@/ui";
import { editorService, notifications, type EditorInput } from "@/workbench/contributions";
import { DiffEditor } from "./DiffEditor";
import { diffInput } from "./diffInput";
import { mergeTitles } from "./conflicts";
import { acceptConflictSide, showConflicts } from "./conflictsUi";
import { confirmDialog } from "./dialogs";
import { MergeChoice } from "./MergeChoice";
import { MergeEditor, conflictCount } from "./MergeEditor";
import { mergeConflictSession, trackMergeCompletion } from "./mergeCompletion";
import { selectMergeFile, useMergeTabs, type MergeData } from "./mergeKind";
import { MergeReview, useMergeChecks } from "./MergeReview";
import { trackMountedMergeTab } from "./mergeSync";
import { baseName, dirName, relTo, stripSlash } from "./model";
import { controlLabel, controlOperation, inProgress, operationTitle } from "./operations";
import { conflictedFiles, repoOf, selectRepo, useVcs, type VcsState } from "./store";
import styles from "./MergeWorkspace.module.css";

type RowState = "open" | "resolved" | "auto";
interface Row {
  key: string;
  state: RowState;
  path: string;
  /** A file renamed on both sides is one conflict with three paths. */
  paths: string[];
  file?: ConflictFile;
}
type Item = Row | { key: string; header: string };
type Filter = "all" | RowState;
interface Count {
  count: number;
  left: number;
}

const isHeader = (item: Item) => "header" in item;
const conflictsIn = (state: Pick<VcsState, "status" | "roots">, repo: string) =>
  conflictedFiles(state.status)
    .map((file) => stripSlash(file.path))
    .filter((path) => repoOf(path, state.roots) === repo);

/** Without the backend's answer: what the status says, each file as an ordinary conflict. */
const plainOverview = (state: VcsState, repo: string): MergeOverview => ({
  sides: {
    operation: state.operations[repo] ?? null,
    reversed: state.operations[repo] === "rebase",
    branch: state.heads[repo]?.head ?? null,
    commit: null,
    otherBranch: null,
  },
  conflicts: conflictsIn(state, repo).map((path) => ({
    path,
    shape: "bothChanged",
    base: null,
    yours: null,
    theirs: null,
    rename: null,
    reused: false,
  })),
  resolved: [...state.resolvedConflicts].filter((path) => repoOf(path, state.roots) === repo),
  autoMerged: [],
});

function useOverview(repo: string): MergeOverview | null {
  const [overview, setOverview] = useState<MergeOverview | null>(null);
  const signature = useVcs((s) =>
    JSON.stringify([
      conflictsIn(s, repo),
      s.operations[repo] ?? null,
      s.heads[repo]?.headCommit ?? null,
      [...s.resolvedConflicts].filter((path) => repoOf(path, s.roots) === repo),
    ]),
  );
  useEffect(() => {
    let alive = true;
    void call(commands.vcsMergeOverview(repo))
      .catch(() => plainOverview(useVcs.getState(), repo))
      .then((found) => alive && setOverview(found));
    return () => {
      alive = false;
    };
  }, [repo, signature]);
  return overview;
}

function rowsOf(overview: MergeOverview, live: ReadonlySet<string>, doneHere: ReadonlySet<string>): Row[] {
  const rows: Row[] = [];
  const renamed = new Map<string, Row>();
  for (const file of overview.conflicts) {
    const path = stripSlash(file.path);
    if (!live.has(path)) continue;
    const from = file.shape === "renamed" ? file.rename?.from : undefined;
    const known = from && renamed.get(from);
    if (known) {
      known.paths.push(path);
      continue;
    }
    const row: Row = { key: path, state: "open", path, paths: [path], file };
    if (from) renamed.set(from, row);
    rows.push(row);
  }
  const open = new Set(rows.flatMap((row) => row.paths));
  const resolved = new Set([...overview.resolved.map(stripSlash), ...doneHere]);
  for (const path of resolved) {
    if (!open.has(path) && !live.has(path)) rows.push({ key: path, state: "resolved", path, paths: [path] });
  }
  for (const path of overview.autoMerged) rows.push({ key: path, state: "auto", path, paths: [path] });
  return rows;
}

const mergesLines = (file: ConflictFile) => file.shape === "bothChanged" || file.shape === "bothAdded";

/** Counts the conflicts of files that weren't opened yet, one file at a time. */
function useCounts(rows: readonly Row[]) {
  const [counts, setCounts] = useState<ReadonlyMap<string, Count>>(new Map());
  const wanted = JSON.stringify(
    rows.flatMap((r) => (r.state === "open" && r.file && mergesLines(r.file) ? [r.path] : [])),
  );
  useEffect(() => {
    let alive = true;
    const load = async () => {
      for (const path of JSON.parse(wanted) as string[]) {
        // oxlint-disable-next-line no-await-in-loop -- one at a time keeps a large merge responsive
        const count = await conflictCount(path).catch(() => null);
        if (!alive) return;
        if (count) setCounts((known) => (known.has(path) ? known : new Map(known).set(path, count)));
      }
    };
    void load();
    return () => {
      alive = false;
    };
  }, [wanted]);
  const report = useCallback((path: string, count: number, left: number) => {
    setCounts((known) => {
      const old = known.get(path);
      return old?.count === count && old.left === left ? known : new Map(known).set(path, { count, left });
    });
  }, []);
  return [counts, report] as const;
}

function rowNote(row: Row, count: Count | undefined): string {
  if (row.state !== "open") return "";
  switch (row.file?.shape) {
    case "deletedByYou":
      return tx("deleted by you");
    case "deletedByThem":
      return tx("deleted by them");
    case "renamed":
      return tx("renamed twice");
    case "submodule":
      return tx("submodule");
    case "link":
      return tx("link");
    default:
      if (!count) return "";
      return count.left ? tx`${count.left} of ${count.count} left` : tx("decided, not saved");
  }
}

export function MergeWorkspace({ input }: { input: EditorInput }) {
  const { repo } = input.data as MergeData;
  const id = useId();
  const overview = useOverview(repo);
  const op = useVcs((s) => inProgress(s.operations[repo] ?? null));
  const head = useVcs((s) => s.heads[repo]?.head ?? null);
  const busy = useVcs((s) => s.remoteBusy !== null);
  const liveKey = useVcs((s) => JSON.stringify(conflictsIn(s, repo)));
  const live = useMemo(() => new Set(JSON.parse(liveKey) as string[]), [liveKey]);
  const [doneHere, setDoneHere] = useState<ReadonlySet<string>>(new Set());
  const [filter, setFilter] = useState<Filter>("all");
  const selected = useMergeTabs((s) => s.selected[repo]);
  const txt = useTxTemplate();
  const goOn = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    // The message that led here would cover the buttons.
    notifications().expire?.("vcs.conflicts");
    return trackMountedMergeTab(input.key);
  }, [input.key]);
  // Another commit of a rebase brings its own conflicts.
  const step = overview?.sides.commit ?? null;
  const [doneStep, setDoneStep] = useState(step);
  if (doneStep !== step) {
    setDoneStep(step);
    setDoneHere(new Set());
  }

  const rows = useMemo(() => (overview ? rowsOf(overview, live, doneHere) : []), [overview, live, doneHere]);
  const [counts, report] = useCounts(rows);
  const open = rows.filter((row) => row.state === "open");
  const resolved = rows.filter((row) => row.state === "resolved");
  const reviewing = !!overview && !open.length && live.size === 0;
  const checks = useMergeChecks(
    repo,
    resolved.map((row) => row.path),
    reviewing && resolved.length > 0,
  );
  const ready = resolved.length === 0 || !!checks;
  const current = rows.find((row) => row.paths.includes(selected ?? "")) ?? open[0] ?? resolved[0] ?? rows[0];

  // The operation went on or was aborted, here or in a terminal: nothing is left to show.
  const had = useRef(false);
  const over = !!overview && !op && live.size === 0;
  useEffect(() => {
    if (op) had.current = true;
    else if (over && had.current) void editorService().closeInput?.(input.key);
  }, [op, over, input.key]);

  const root = useRef<HTMLDivElement>(null);
  const asked = useMergeTabs((s) => s.wantsFocus === repo) && !!overview;
  useEffect(() => {
    if (!asked) return;
    useMergeTabs.setState({ wantsFocus: null });
    // A file still loading takes the focus over from here once it is ready.
    (root.current?.querySelector<HTMLElement>("[data-merge-file]") ?? root.current)?.focus();
  }, [asked]);

  useEffect(() => {
    // Enter then continues: the last decision may have been made without the mouse.
    const now = document.activeElement;
    if (reviewing && ready && (now === document.body || now === root.current)) goOn.current?.focus();
  }, [reviewing, ready]);

  const select = (path: string | undefined) => selectMergeFile(repo, path);
  const onResolved = useCallback(
    (path: string) => {
      setDoneHere((done) => new Set([...done, path]));
      const left = open.filter((row) => !row.paths.includes(path));
      const at = open.findIndex((row) => row.paths.includes(path));
      selectMergeFile(repo, (left.find((row) => open.indexOf(row) > at) ?? left[0])?.path);
    },
    [open, repo],
  );

  const carryOn = async () => {
    if (
      checks?.markers.length &&
      !(await confirmDialog({
        title: "Conflict Markers Left",
        message: "Some files still contain conflict markers. Continue anyway?",
        okLabel: "Continue Anyway",
        danger: true,
      }))
    )
      return;
    if (op !== "merge")
      return op ? controlOperation("continue", op, repo) : void editorService().closeInput?.(input.key);
    const project = useProject.getState().project;
    const session =
      mergeConflictSession(repo) ?? (project ? await trackMergeCompletion([repo], project, () => {}) : null);
    if (!session) return void selectRepo(repo).then(() => executeAction("vcs.commit"));
    const other = session.roots.find((root) => root !== repo && conflictsIn(useVcs.getState(), root).length);
    if (other) return showConflicts({ mergeRepo: other });
    await session.finish();
  };

  if (!overview)
    return (
      <div className={styles.empty}>
        <Spinner size={14} />
      </div>
    );
  if (!rows.length && !op)
    return (
      <div className={styles.empty}>
        <T>No merge conflicts</T>
      </div>
    );

  const total = open.length + resolved.length;
  const place = [...resolved, ...open].findIndex((row) => row === current);
  const shown = rows.filter((row) => filter === "all" || row.state === filter);
  const items: Item[] = (
    [
      ["open", tx("Undecided")],
      ["resolved", tx("Resolved")],
      ["auto", tx("Merged by Git")],
    ] as const
  ).flatMap(([state, header]) => {
    const of = shown.filter((row) => row.state === state);
    return of.length ? [{ key: `:${state}`, header: `${header} (${of.length})` }, ...of] : [];
  });
  const titles = mergeTitles(overview.sides);
  const rename = current?.file?.shape === "renamed" ? null : current?.file?.rename;
  return (
    <div ref={root} className={styles.root} tabIndex={-1}>
      <header className={styles.header}>
        <span className={styles.title}>{op ? operationTitle(op, head) : tx("Conflicts")}</span>
        <span className={styles.subtitle} title={`${txt(titles.yours)} / ${txt(titles.theirs)}`}>
          {/* A resolved stash leaves nothing in the repository that says what the sides were. */}
          {(op || open.length > 0) && tx`Yours: ${txt(titles.yours)}. Theirs: ${txt(titles.theirs)}.`}
        </span>
        <span className={styles.place} role="status">
          {open.length
            ? tx`File ${place + 1} of ${total}`
            : total === 1
              ? tx`${total} file resolved`
              : tx`${total} files resolved`}
        </span>
        {op && (
          <Button size="small" disabled={busy} onClick={() => void controlOperation("abort", op, repo)}>
            <T>Abort</T>
          </Button>
        )}
        {op === "merge" && !open.length && (
          <Button size="small" onClick={() => void selectRepo(repo).then(() => executeAction("vcs.commit"))}>
            <T>Edit Message…</T>
          </Button>
        )}
        <Button
          ref={goOn}
          size="small"
          variant={open.length ? "secondary" : "primary"}
          disabled={busy || !reviewing}
          onClick={() => void carryOn()}
        >
          {op ? <T>{controlLabel(op, "continue")}</T> : <T>Done</T>}
        </Button>
      </header>
      <SplitGroup className={styles.body} orientation="horizontal">
        <SplitPanel id={`${id}-files`} className={styles.files} minSize="140px" defaultSize="20%">
          <Select
            className={styles.filter}
            aria-label={tx("Files to show")}
            value={filter}
            onChange={(value) => setFilter(value as Filter)}
            options={[
              { value: "all", label: "All Files" },
              { value: "open", label: "Undecided" },
              { value: "resolved", label: "Resolved" },
              { value: "auto", label: "Merged by Git" },
            ]}
          />
          <List
            items={items}
            getKey={(item) => item.key}
            isSection={isHeader}
            renderSection={(item) => "header" in item && item.header}
            activeIndex={items.findIndex((item) => item.key === current?.key)}
            onSelect={(index) => {
              const item = items[index];
              if (item && "path" in item) select(item.path);
            }}
            aria-label={tx("Files of this merge")}
            className={styles.list}
            onContextMenu={(item, _index, e) => {
              if (!("path" in item)) return;
              e.preventDefault();
              showContextMenu(e, [
                ...(item.state === "open"
                  ? [
                      {
                        id: "yours",
                        label: "Accept Yours for the Whole File",
                        run: () =>
                          void acceptConflictSide(item.paths, "ours").then((ok) => ok && onResolved(item.path)),
                      },
                      {
                        id: "theirs",
                        label: "Accept Theirs for the Whole File",
                        run: () =>
                          void acceptConflictSide(item.paths, "theirs").then((ok) => ok && onResolved(item.path)),
                      },
                    ]
                  : []),
                ...(item.state === "resolved"
                  ? [{ kind: "action" as const, action: "vcs.revertResolved", arg: item.paths, label: "Reopen…" }]
                  : []),
                {
                  id: "open",
                  label: "Open File",
                  run: () => void editorService().openFile(item.path, { focus: true }),
                },
              ]);
            }}
            renderItem={(item) => {
              if (!("path" in item)) return null;
              const dir = dirName(relTo(repo, item.path));
              const count = counts.get(item.path);
              // Git remembers an answer to it, which the user has not looked at yet.
              const known = item.file?.reused && count?.left !== 0;
              const note = known ? tx("resolved before") : rowNote(item, count);
              return (
                <span className={styles.row} title={relTo(repo, item.path)} data-state={item.state}>
                  <Icon
                    name={
                      item.state === "open"
                        ? "warning"
                        : item.state === "resolved"
                          ? "check"
                          : fileIconName(baseName(item.path), item.path)
                    }
                    size={14}
                  />
                  <span className={styles.rowName}>{baseName(item.path)}</span>
                  {note ? (
                    <span className={styles.rowNote}>{note}</span>
                  ) : (
                    dir && <span className={styles.rowDir}>{dir}</span>
                  )}
                </span>
              );
            }}
          />
        </SplitPanel>
        <SplitHandle aria-label={tx("Resize the file list")} />
        <SplitPanel id={`${id}-main`} className={styles.main} minSize="320px">
          {rename && (
            <p className={styles.renamed}>
              {rename.yours
                ? tx`You renamed ${baseName(rename.from)} to ${baseName(rename.yours)}.`
                : tx`The other side renamed ${baseName(rename.from)} to ${baseName(rename.theirs ?? "")}.`}
            </p>
          )}
          {reviewing && (
            <MergeReview goesOn={!!op} checks={resolved.length ? checks : { markers: [], errors: [], checked: 0 }} />
          )}
          {current?.state === "open" && current.file ? (
            mergesLines(current.file) ? (
              <MergeEditor
                key={current.path}
                path={current.path}
                next={open.length > 1 ? "file" : "review"}
                onResolved={onResolved}
                onProgress={report}
              />
            ) : (
              <MergeChoice
                key={current.path}
                file={current.file}
                paths={current.paths}
                sides={overview.sides}
                onResolved={onResolved}
              />
            )
          ) : (
            current && <ResultDiff key={current.path} path={current.path} state={current.state} />
          )}
        </SplitPanel>
      </SplitGroup>
    </div>
  );
}

/** What a finished file looks like next to the version before the merge. */
function ResultDiff({ path, state }: { path: string; state: RowState }) {
  const input = useMemo(
    () =>
      diffInput({
        path,
        left: { type: "rev", rev: "HEAD", label: tx("Before the merge") },
        right: { type: "worktree", label: tx("Result") },
        embedded: true,
      }),
    [path],
  );
  return (
    <>
      {state === "resolved" && (
        <div className={styles.resolvedBar}>
          <span>{tx`${baseName(path)} is resolved.`}</span>
          <Button size="small" onClick={() => void executeAction("vcs.revertResolved", [path])}>
            <T>Reopen Conflict…</T>
          </Button>
        </div>
      )}
      <div className={styles.diff}>
        <DiffEditor input={input} />
      </div>
    </>
  );
}
