import type { Commit } from "@/bindings";
import type { ReactNode } from "react";
import { fontWeightOf } from "@/platform/editorSettings";
import { resolveMonoFont } from "@/platform/fonts";
import { tx } from "@/platform/i18n";
import { useProject } from "@/platform/project";
import styles from "./GitLog.module.css";

const identityText = (text: string): ReactNode => text;

export function CommitMessageContent({
  commit,
  message,
  compact = false,
  renderText = identityText,
  revision = commit.shortId,
}: {
  commit: Commit;
  message: string;
  compact?: boolean;
  renderText?: (text: string) => ReactNode;
  revision?: ReactNode;
}) {
  const editor = useProject((s) => s.settings?.editor);
  const { family, size } = resolveMonoFont(undefined, editor);
  const [subject = "", ...bodyLines] = message.trimEnd().split("\n");
  const body = compact ? "" : bodyLines.join("\n").replace(/^\n+/, "");
  return (
    <>
      <div className={styles.messageText}>
        <div className={styles.subjectLine}>{renderText(subject)}</div>
        {/* The body keeps the editor font: authors align lists and wrap lines for it. */}
        {body && (
          <div
            className={styles.fullMessage}
            style={{ fontFamily: family, fontSize: size, fontWeight: fontWeightOf(editor?.fontWeight, 400) }}
          >
            {renderText(body)}
          </div>
        )}
      </div>
      <div className={styles.meta}>
        {revision} {commit.author}
        {/* Subversion and Perforce record a user name only. */}
        {commit.email ? <> &lt;{commit.email}&gt;</> : null}
        {commit.timeMs ? " " + tx`on ${new Date(commit.timeMs).toLocaleString()}` : ""}
      </div>
    </>
  );
}
