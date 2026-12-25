/**
 * Version Control pages (IDEA layout): Version Control, Commit, Confirmation,
 * Directory Mappings, Issue Navigation, Shelf, Git (the vcs feature adds Log).
 * Behaviour lives in the vcs feature, which reads `vcs.*` through
 * `platform/workflowSettings`.
 */
import { useEffect, useId, useState } from "react";
import clsx from "clsx";
import { call, commands, isTauri } from "@/platform/ipc";
import { WORKFLOW_LIMITS } from "@/platform/workflowSettings";
import { Button, Input, Radio, Select, type SelectOption, T } from "@/ui";
import { Row, SearchLabel, SettingSelect } from "../components/Form";
import { useSetting } from "../components/context";
import type { AgentModelCatalog, AgentProvider, FetchTagsMode } from "@/bindings";
import type { PageSpec } from "./spec";
import { BoundToggle, Grid, Indented, RadioRow, ToggleNumber } from "./workflowControls";
import styles from "./Workflow.module.css";
import gitStyles from "./GitSettings.module.css";
import { GitSigningRow } from "./GitSigningRow";
import { tx } from "@/platform/i18n";

const L = WORKFLOW_LIMITS;

// ---------------------------------------------------------------------------
// Git

function GitExecutableRow() {
  const [path, setPath] = useSetting<string>("vcs.git.executable");
  const [detected, setDetected] = useState<string | null>(null);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const [testing, setTesting] = useState(false);
  const id = useId();
  useEffect(() => {
    if (!isTauri()) return;
    void commands.vcsDetectedGit().then(setDetected, () => undefined);
  }, []);
  const test = async () => {
    setTesting(true);
    setResult(null);
    try {
      const info = await call(commands.vcsGitVersion(path));
      setResult({ ok: true, text: `${info.version.replace(/^git version/, "Git version is")} (${info.path})` });
    } catch (e) {
      setResult({ ok: false, text: e instanceof Error ? e.message : String(e) });
    } finally {
      setTesting(false);
    }
  };
  return (
    <div className={gitStyles.executable}>
      <Row
        label="Path to Git executable"
        htmlFor={id}
        hint={
          result ? (
            <span className={clsx(gitStyles.testResult, result.ok ? styles.ok : styles.error)} role="status">
              {result.text}
            </span>
          ) : undefined
        }
      >
        <div className={gitStyles.executableControls}>
          <Input
            id={id}
            mono
            value={path}
            placeholder={detected ? tx`Auto-detected: ${detected}` : "Auto-detected"}
            onChange={(e) => {
              setPath(e.target.value);
              setResult(null);
            }}
          />
          <Button disabled={testing || !isTauri()} onClick={() => void test()}>
            <T>Test</T>
          </Button>
        </div>
      </Row>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Subversion

function ProtectedBranchesRow() {
  const [value, set] = useSetting<string>("vcs.git.protectedBranches");
  const id = useId();
  return (
    <Row
      label="Protected branches"
      htmlFor={id}
      hint="Force push is not allowed to these branches. Separate patterns with ; (wildcards * and ? are supported)."
    >
      <Input id={id} className={gitStyles.branchPatterns} value={value} onChange={(e) => set(e.target.value)} />
    </Row>
  );
}

/** Key prefix of a saved SSH private key passphrase (`ide-ssh::git_creds::SSH_KEY`). */
const SSH_KEY = "ssh-key:";

/** Saved git HTTPS credentials and SSH key passphrases (Settings › Git › Passwords): list and forget. */
function GitCredentialsRow() {
  const [hosts, setHosts] = useState<string[]>([]);
  useEffect(() => {
    if (!isTauri()) return;
    void commands.gitCredentials().then(setHosts, () => undefined);
  }, []);
  const forget = async (key: string) => {
    await commands.gitCredentialForget(key);
    setHosts((h) => h.filter((k) => k !== key));
  };
  if (hosts.length === 0)
    return (
      <Row
        label="Passwords"
        hint={
          'Credentials the IDE answers git\'s HTTPS prompts and SSH key passphrase prompts with. Saved after a successful fetch / pull / push when "Remember for this host" or "Save passphrase" was checked.'
        }
      >
        <span className={styles.empty}>
          <T>No saved credentials</T>
        </span>
      </Row>
    );
  return (
    <Row
      label="Passwords"
      stacked
      hint={
        "Credentials the IDE answers git's HTTPS prompts and SSH key passphrase prompts with, stored in the app's own secret file (not git's credential.helper). A rejected credential is forgotten automatically."
      }
    >
      <div className={styles.tableBox}>
        <table className={styles.table} aria-label={tx("Saved git credentials")}>
          <tbody>
            {hosts.map((h) => (
              <tr key={h}>
                <td>
                  {h.startsWith(SSH_KEY) ? (
                    <>
                      <T>SSH Key Passphrase</T> <span className={styles.mono}>{h.slice(SSH_KEY.length)}</span>
                    </>
                  ) : (
                    <span className={styles.mono}>{h}</span>
                  )}
                </td>
                <td style={{ width: 90 }}>
                  <Button size="small" onClick={() => void forget(h)}>
                    <T>Forget</T>
                  </Button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </Row>
  );
}

function LargeFilesRow() {
  return (
    <ToggleNumber
      toggleKey="vcs.git.warnLargeFiles"
      numberKey="vcs.git.largeFileMb"
      label="Warn when committing files larger than"
      unit="MB"
      {...L.largeFileMb}
    />
  );
}

function InlineBlameRows() {
  const [show] = useSetting<boolean>("vcs.git.inlineBlame");
  return (
    <>
      <BoundToggle k="vcs.git.inlineBlame" label="Show inline blame for the current line" />
      <Indented>
        <BoundToggle
          k="vcs.git.inlineBlameClickable"
          label="Open the commit when the inline blame is clicked"
          disabled={!show}
        />
      </Indented>
    </>
  );
}

function PushDialogRows() {
  const [show] = useSetting<boolean>("vcs.git.showPushDialog");
  return (
    <>
      <BoundToggle k="vcs.git.showPushDialog" label="Show Push dialog for Commit and Push" />
      <Indented>
        <BoundToggle
          k="vcs.git.pushDialogOnlyProtected"
          label="Show Push dialog only when committing to protected branches"
          disabled={!show}
        />
      </Indented>
    </>
  );
}

function GitUpdateMethodRow() {
  const [method, setMethod] = useSetting<"merge" | "rebase">("vcs.git.updateMethod");
  const name = useId();
  return (
    <div>
      <Row label="Update method">
        <div className={gitStyles.updateMethods} role="radiogroup" aria-label={tx("Update method")}>
          <Radio
            name={name}
            checked={method === "merge"}
            onChange={() => setMethod("merge")}
            label={<SearchLabel text="Merge" />}
          />
          <Radio
            name={name}
            checked={method === "rebase"}
            onChange={() => setMethod("rebase")}
            label={<SearchLabel text="Rebase" />}
          />
        </div>
      </Row>
    </div>
  );
}

const INCOMING: SelectOption[] = [
  { value: "auto", label: "Auto" },
  { value: "always", label: "Always" },
  { value: "check", label: "Check without fetching" },
  { value: "never", label: "Never" },
];

const FETCH_TAGS: SelectOption<FetchTagsMode>[] = [
  { value: "auto", label: "Auto", detail: "Follow Git config" },
  { value: "sync", label: "Sync", detail: "Delete local tags missing on remote" },
  { value: "always", label: "Always", detail: "Fetch all remote tags" },
  { value: "never", label: "Never", detail: "Disable automatic tag fetching" },
];

// ---------------------------------------------------------------------------
// Commit

function MessageLimits() {
  const [limitBody] = useSetting<boolean>("vcs.commit.limitBody");
  const [limitSubject] = useSetting<boolean>("vcs.commit.limitSubject");
  const anyLimit = limitBody || limitSubject;
  return (
    <>
      <ToggleNumber
        toggleKey="vcs.commit.limitSubject"
        numberKey="vcs.commit.subjectLimit"
        label="Limit subject line"
        {...L.messageLimit}
      />
      <ToggleNumber
        toggleKey="vcs.commit.limitBody"
        numberKey="vcs.commit.bodyLimit"
        label="Limit body line"
        {...L.messageLimit}
      />
      <Indented>
        <BoundToggle k="vcs.commit.showRightMargin" label="Show right margin" disabled={!anyLimit} />
        <BoundToggle k="vcs.commit.wrapAtMargin" label="Wrap when typing reaches right margin" disabled={!limitBody} />
      </Indented>
    </>
  );
}

const AUTOMATIC = "";

/** The installed coding agents, as the agents feature reports them; empty where agents can't run. */
function useInstalledAgents(): AgentProvider[] {
  const [agents, setAgents] = useState<AgentProvider[]>([]);
  useEffect(() => {
    if (!isTauri()) return;
    let live = true;
    call(commands.agentProviders())
      .then((all) => live && setAgents(all.filter((p) => p.installed)))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);
  return agents;
}

type ModelCatalog = Pick<AgentModelCatalog, "config" | "thoughtLevels">;

/** The models `agent` offers, from its catalog; asks the agent for it once when it hasn't reported one. */
function useModelCatalog(agent: AgentProvider | undefined): ModelCatalog | undefined {
  const [catalog, setCatalog] = useState<{ provider: string } & ModelCatalog>();
  const id = agent?.id;
  useEffect(() => {
    if (!id) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let polls = 0;
    const load = () =>
      call(commands.agentRefreshModels(id, false, null))
        .then((c) => {
          if (!live) return;
          setCatalog(c);
          if (c.refreshing && ++polls < CATALOG_POLLS) timer = setTimeout(load, CATALOG_POLL_MS);
        })
        .catch(() => {});
    void load();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [id]);
  if (!agent) return undefined;
  const fresh = catalog?.provider === agent.id && catalog.config.some((o) => o.category === "model");
  return fresh ? catalog : { config: agent.config, thoughtLevels: agent.thoughtLevels ?? {} };
}

const CATALOG_POLL_MS = 1_500;
const CATALOG_POLLS = 40;

/** `values` as options after `automatic`, keeping a saved value the agent no longer lists. */
function choiceOptions(
  automatic: string,
  values: readonly { value: string; name: string }[],
  saved: string,
): SelectOption<string>[] {
  const options = [
    { value: AUTOMATIC, label: automatic },
    ...values.map((v) => ({ value: v.value, verbatim: true, label: v.name })),
  ];
  return saved && !values.some((v) => v.value === saved)
    ? [...options, { value: saved, verbatim: true, label: saved }]
    : options;
}

function CommitAgentRows() {
  const agents = useInstalledAgents();
  const [agent, setAgent] = useSetting<string>("vcs.commit.agent");
  const [model, setModel] = useSetting<string>("vcs.commit.agentModel");
  const [effort, setEffort] = useSetting<string>("vcs.commit.agentEffort");
  const catalog = useModelCatalog(agents.find((p) => p.id === agent));
  const models = catalog?.config.find((o) => o.category === "model");
  const shown = model || models?.current;
  const levels = (shown ? catalog?.thoughtLevels[shown] : undefined)?.find((o) => o.category === "thought_level");
  const agentOptions = choiceOptions(
    tx("Automatic (the agent of the latest task)"),
    agents.map((p) => ({ value: p.id, name: p.name })),
    agent,
  );
  const pick = (next: string) => {
    if (next === agent) return;
    setAgent(next);
    setModel(AUTOMATIC);
    setEffort(AUTOMATIC);
  };
  return (
    <>
      <Row label="Agent" hint="Commit messages are short: a fast model with low effort is usually enough.">
        <Select value={agent} options={agentOptions} onChange={pick} aria-label={tx("Agent")} />
      </Row>
      <Row label="Model" disabled={!agent}>
        <Select
          value={model}
          options={choiceOptions(tx("The agent's current model"), models?.values ?? [], model)}
          onChange={(next) => {
            setModel(next);
            setEffort(AUTOMATIC);
          }}
          disabled={!agent}
          aria-label={tx("Model")}
        />
      </Row>
      <Row label="Effort" disabled={!agent}>
        <Select
          value={effort}
          options={choiceOptions(tx("The agent's default"), levels?.values ?? [], effort)}
          onChange={setEffort}
          disabled={!agent}
          aria-label={tx("Effort")}
        />
      </Row>
    </>
  );
}

function AgentInstructionsRow() {
  const [value, set] = useSetting<string>("vcs.commit.agentInstructions");
  const id = useId();
  return (
    <Row
      label="Instructions for Generate Commit Message with Agent"
      htmlFor={id}
      hint="Added to the agent's prompt, e.g. a commit format, issue key prefixes or the language to write in."
      stacked
    >
      <textarea
        id={id}
        className={styles.instructions}
        rows={4}
        spellCheck={false}
        placeholder={tx(
          "Use Conventional Commits (feat:, fix:, …) and start with the issue key if the branch has one.",
        )}
        value={value}
        onChange={(e) => set(e.target.value)}
      />
    </Row>
  );
}

function CommitChecks() {
  const [nonModal] = useSetting<boolean>("vcs.commit.nonModal");
  return (
    <Grid
      left={
        <>
          <BoundToggle
            k="vcs.commit.analyzeCode"
            label="Analyze code"
            hint="Reports errors and warnings from language servers."
          />
          <BoundToggle k="vcs.commit.checkTodo" label="Check TODO" hint="Looks for TODO and FIXME in added lines." />
          <BoundToggle k="vcs.commit.cleanup" label="Cleanup" hint="Applies fix-all code actions." />
          <BoundToggle
            k="vcs.commit.fixOnCommit"
            label="Fix Ruff safe lint issues"
            hint="Runs ruff check --fix-only on Python files before composing the commit. This does not format code."
          />
        </>
      }
      right={
        <>
          <BoundToggle k="vcs.commit.reformat" label="Reformat code" />
          <BoundToggle k="vcs.commit.optimizeImports" label="Optimize imports" />
          <BoundToggle
            k="vcs.commit.postponeSlowChecks"
            label="Run advanced checks after commit"
            hint="Runs code analysis and TODO checks in the background after a local commit. Commit and Push checks them first."
            disabled={!nonModal}
          />
        </>
      }
    />
  );
}

// ---------------------------------------------------------------------------
// Issue Navigation

export const VCS_PAGES: PageSpec[] = [
  // No sections: the page links to its sub-pages.
  { id: "vcs", title: "Version Control", order: 300, keywords: ["git", "vcs", "history"] },
  {
    id: "vcs.commit",
    title: "Commit",
    order: 1,
    projectScope: true,
    keywords: ["commit checks", "commit message", "modal commit", "commit dialog"],
    sections: [
      {
        options: [
          {
            kind: "toggle",
            key: "vcs.commit.nonModal",
            label: "Use non-modal commit interface",
            hint: "When off, Local Changes and Stash are tabs of the Git tool window and Commit opens a dialog.",
          },
          {
            kind: "toggle",
            key: "vcs.commit.includeChangesByDefault",
            label: "Include changes in the commit by default",
          },
          { kind: "toggle", key: "vcs.commit.clearInitialMessage", label: "Clear initial commit message" },
        ],
      },
      {
        title: "Commit Message Inspections",
        options: [
          { kind: "toggle", key: "vcs.commit.blankLineAfterSubject", label: "Blank line between subject and body" },
          {
            kind: "custom",
            label: "Limit subject line",
            keywords: ["Limit body line", "Show right margin", "Wrap when typing reaches right margin"],
            component: MessageLimits,
          },
        ],
      },
      {
        title: "Commit Message Generation",
        options: [
          {
            kind: "toggle",
            key: "vcs.commit.agentButton",
            label: "Show the Generate Commit Message with Agent button",
          },
          {
            kind: "custom",
            label: "Agent",
            keywords: ["agent", "ai", "model", "effort", "thinking", "reasoning", "generate commit message"],
            component: CommitAgentRows,
          },
          {
            kind: "custom",
            label: "Instructions for Generate Commit Message with Agent",
            keywords: ["agent", "ai", "prompt", "conventional commits"],
            component: AgentInstructionsRow,
          },
        ],
      },
      {
        title: "Commit Checks",
        options: [
          {
            kind: "custom",
            label: "Analyze code",
            keywords: [
              "Check TODO",
              "Reformat code",
              "Optimize imports",
              "Cleanup",
              "Fix Ruff safe lint issues",
              "before commit",
            ],
            component: CommitChecks,
          },
        ],
      },
    ],
  },
  {
    id: "vcs.git",
    title: "Git",
    order: 8,
    projectScope: true,
    keywords: ["git", "executable", "push", "pull", "update", "disable git"],
    master: {
      key: "vcs.git.enabled",
      label: "Enable Git integration",
      hint: "Off, the IDE runs no git: repositories are not detected, and Git actions, menus and tool windows are hidden. Applies to all projects.",
      scope: "global",
    },
    sections: [
      {
        options: [
          {
            kind: "custom",
            label: "Path to Git executable",
            keywords: ["Test", "git version"],
            component: GitExecutableRow,
          },
          {
            kind: "custom",
            label: "Recursively clone submodules",
            keywords: ["clone", "submodules"],
            component: () => (
              <BoundToggle
                k="vcs.git.cloneSubmodules"
                label="Recursively clone submodules"
                hint={<T>Applies to all projects.</T>}
                scope="global"
              />
            ),
          },
          {
            kind: "custom",
            label: "GPG signing",
            keywords: ["Configure GPG Signature…", "Signing key", "Sign commits with GPG"],
            component: GitSigningRow,
          },
          {
            kind: "custom",
            label: "Show inline blame for the current line",
            keywords: ["Open the commit when the inline blame is clicked"],
            component: InlineBlameRows,
          },
          {
            kind: "toggle",
            key: "vcs.git.showBranchInProjectView",
            label: "Show the current branch beside repository roots in the Project view",
            hint: "Only applies to projects with several Git repositories.",
          },
          {
            kind: "toggle",
            key: "vcs.git.showSyncDetailsInProjectView",
            label: "Also show incoming/outgoing commits and local changes in the Project view",
            hint: "Only applies to projects with several Git repositories and when the branch is shown.",
          },
          {
            kind: "toggle",
            key: "vcs.git.syncBranchOperations",
            label: "Execute branch operations on all repositories",
            hint: "Only applies to projects with several Git repositories.",
          },
          {
            kind: "toggle",
            key: "vcs.git.cliStatus",
            label: "Detect changes with the Git command line",
            hint: "Slower, but matches git status where encryption or file protection software makes files look modified.",
          },
        ],
      },
      {
        title: "Commit",
        options: [
          {
            kind: "toggle",
            key: "vcs.git.stagingArea",
            label: "Enable staging area",
            hint: "Commit works on the Git index: stage and unstage changes instead of checking them. Change lists are not used. Only for the non-modal commit interface.",
          },
          { kind: "toggle", key: "vcs.git.warnCrlf", label: "Warn if CRLF line separators are about to be committed" },
          {
            kind: "toggle",
            key: "vcs.git.warnDetachedHead",
            label: "Warn when committing in detached HEAD or during rebase",
          },
          {
            kind: "custom",
            label: "Warn when committing files larger than",
            keywords: ["MB"],
            component: LargeFilesRow,
          },
          {
            kind: "toggle",
            key: "vcs.git.warnBadFileNames",
            label: "Warn when committing files with names that might cause issues on other systems",
          },
          {
            kind: "toggle",
            key: "vcs.git.addCherryPickOrigin",
            label: "Record the source of cherry-picked commits from protected branches",
            hint: "Adds the source commit hash to the commit message.",
          },
          {
            kind: "custom",
            label: "On empty cherry-pick",
            keywords: ["Skip commit", "Create empty commit"],
            component: () => (
              <RadioRow
                k="vcs.git.emptyCherryPick"
                label="On empty cherry-pick"
                hint={<T>Applies to all projects.</T>}
                scope="global"
                choices={[
                  { value: "skip", label: "Skip commit" },
                  { value: "createEmpty", label: "Create empty commit" },
                ]}
              />
            ),
          },
          {
            kind: "toggle",
            key: "vcs.git.signOff",
            label: "Sign-off commit",
            hint: "Adds a Signed-off-by trailer by default; it can still be switched per commit in Commit Options.",
          },
        ],
      },
      {
        title: "Push",
        options: [
          {
            kind: "toggle",
            key: "vcs.git.autoUpdateOnPushRejected",
            label: "Auto-update if push of the current branch was rejected",
          },
          {
            kind: "custom",
            label: "Show Push dialog for Commit and Push",
            keywords: ["Show Push dialog only when committing to protected branches"],
            component: PushDialogRows,
          },
          { kind: "custom", label: "Protected branches", keywords: ["force push"], component: ProtectedBranchesRow },
        ],
      },
      {
        title: "Update",
        options: [
          {
            kind: "custom",
            label: "Update method",
            keywords: ["Merge", "Rebase", "pull"],
            component: GitUpdateMethodRow,
          },
          {
            kind: "custom",
            label: "Clean working tree using",
            keywords: ["Shelve", "Stash", "Smart Checkout"],
            component: () => (
              <RadioRow
                k="vcs.git.saveChangesPolicy"
                label="Clean working tree using"
                choices={[
                  { value: "shelve", label: "Shelve" },
                  { value: "stash", label: "Stash" },
                ]}
              />
            ),
          },
          {
            kind: "custom",
            label: "Explicitly check for incoming commits on remotes",
            keywords: ["Auto", "Always", "Never", "fetch", "check remote refs"],
            component: () => (
              <SettingSelect
                k="vcs.git.incomingCheck"
                label="Explicitly check for incoming commits on remotes"
                options={INCOMING}
                hint="Check without fetching looks up remote branch tips. Auto and Always fetch in the background. Auto skips a failing remote for one check before retrying."
              />
            ),
          },
          {
            kind: "number",
            key: "vcs.git.incomingCheckInterval",
            label: "Check for incoming commits every",
            ...L.incomingCheckInterval,
            integer: true,
            unit: "min",
          },
          {
            kind: "custom",
            label: "Fetch tags",
            keywords: ["Auto", "Sync", "Always", "Never", "prune"],
            component: () => (
              <SettingSelect k="vcs.git.fetchTagsMode" label="Fetch tags" options={FETCH_TAGS} alignDetails />
            ),
          },
        ],
      },
      {
        title: "Passwords",
        options: [
          {
            kind: "custom",
            label: "Passwords",
            keywords: ["credentials", "remember", "forget", "https"],
            component: GitCredentialsRow,
          },
        ],
      },
      {
        title: "Stash",
        options: [
          { kind: "toggle", key: "vcs.git.combineStashAndShelf", label: "Combine stashes and shelves in one tab" },
          {
            kind: "custom",
            label: "Compare stashed changes when showing a diff",
            keywords: ["With the local version of a file", "With the parent commit"],
            component: () => (
              <RadioRow
                k="vcs.git.stashDiffTarget"
                label="Compare stashed changes when showing a diff"
                hint={<T>Applies to all projects.</T>}
                scope="global"
                choices={[
                  { value: "local", label: "With the local version of a file" },
                  { value: "parent", label: "With the parent commit" },
                ]}
              />
            ),
          },
        ],
      },
    ],
  },
];
