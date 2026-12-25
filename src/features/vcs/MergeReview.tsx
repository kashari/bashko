/** The last step of a merge: what is left to look at before it goes on. */
import { useEffect, useState } from "react";
import type { LeftoverMarker } from "@/bindings";
import { tx } from "@/platform/i18n";
import { call, commands, nextRequestId } from "@/platform/ipc";
import { Icon, Spinner, T } from "@/ui";
import { editorService } from "@/workbench/contributions";
import { baseName } from "./model";
import { readWorkingText } from "./ops";
import styles from "./MergeWorkspace.module.css";

interface LanguageError {
  path: string;
  line: number;
  message: string;
}
export interface MergeChecks {
  markers: LeftoverMarker[];
  errors: LanguageError[];
  /** How many files a language server looked at. */
  checked: number;
}

/** Starting a server for every file of a large merge would take longer than the look is worth. */
const LANGUAGE_CHECK_LIMIT = 40;

async function languageErrors(path: string): Promise<LanguageError[] | null> {
  const text = await readWorkingText(path);
  if (text === null) return null;
  const found = await call(commands.lspSnapshotDiagnostics(path, text, nextRequestId())).catch(() => null);
  return (
    found &&
    found
      .filter((d) => d.severity === "error")
      .map((d) => ({ path, line: d.range.start.line, message: d.message.split("\n")[0]! }))
  );
}

/** Looks for markers and language errors in the resolved files; null while it is looking. */
export function useMergeChecks(repo: string, paths: readonly string[], active: boolean): MergeChecks | null {
  const [checks, setChecks] = useState<{ key: string; found: MergeChecks } | null>(null);
  const key = JSON.stringify([repo, paths]);
  useEffect(() => {
    if (!active) return;
    let alive = true;
    const [root, files] = JSON.parse(key) as [string, string[]];
    const load = async () => {
      const markers = await call(commands.vcsLeftoverMarkers(root, files)).catch((): LeftoverMarker[] => []);
      if (!alive) return;
      setChecks({ key, found: { markers, errors: [], checked: 0 } });
      const found = await Promise.all(files.slice(0, LANGUAGE_CHECK_LIMIT).map(languageErrors));
      const looked = found.filter((errors) => errors !== null);
      if (alive) setChecks({ key, found: { markers, errors: looked.flat(), checked: looked.length } });
    };
    void load();
    // Fixing a file in the editor and coming back checks it again.
    const again = () => void load();
    window.addEventListener("focus", again);
    return () => {
      alive = false;
      window.removeEventListener("focus", again);
    };
  }, [key, active]);
  return active && checks?.key === key ? checks.found : null;
}

export function MergeReview({ checks, goesOn }: { checks: MergeChecks | null; goesOn: boolean }) {
  const open = (path: string, line: number) =>
    void editorService().openFile(path, { focus: true, selection: { line, col: 0 } });
  return (
    <div className={styles.review}>
      <p className={styles.reviewTitle}>
        {goesOn ? (
          <T>Every conflict is resolved. Look over the result, then continue.</T>
        ) : (
          <T>Every conflict is resolved. Look over the result.</T>
        )}
      </p>
      {!checks ? (
        <Spinner size={14} />
      ) : (
        <ul className={styles.findings}>
          {checks.markers.length ? (
            checks.markers.map(({ path, line }) => (
              <li key={`${path}:${line}`} data-bad>
                <Icon name="warning" size={14} />
                <button type="button" className={styles.findingLink} onClick={() => open(path, line)}>
                  {tx`${baseName(path)}, line ${line + 1}: a conflict marker is still there`}
                </button>
              </li>
            ))
          ) : (
            <li>
              <Icon name="check" size={14} />
              <T>No conflict markers are left.</T>
            </li>
          )}
          {checks.errors.map(({ path, line, message }) => (
            <li key={`${path}:${line}:${message}`} data-bad>
              <Icon name="error" size={14} />
              <button type="button" className={styles.findingLink} onClick={() => open(path, line)}>
                {tx`${baseName(path)}, line ${line + 1}: ${message}`}
              </button>
            </li>
          ))}
          {checks.checked > 0 && !checks.errors.length && (
            <li>
              <Icon name="check" size={14} />
              {checks.checked === 1
                ? tx`No language errors in ${checks.checked} file.`
                : tx`No language errors in ${checks.checked} files.`}
            </li>
          )}
        </ul>
      )}
    </div>
  );
}
