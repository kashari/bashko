/** Signs GitHub CLI in through the browser: shows the one-time code and waits until it was entered. */
import { Channel } from "@tauri-apps/api/core";
import clsx from "clsx";
import { useEffect, useRef, useState } from "react";
import { tx } from "@/platform/i18n";
import { call, commands, isCancelled, nextRequestId, type GhSignInPrompt } from "@/platform/ipc";
import { openExternalUrl } from "@/platform/openUrl";
import { Button, Dialog, Spinner, T, copyText, selectableText } from "@/ui";
import styles from "./GithubSignInDialog.module.css";

export function GithubSignInDialog({ onClose, onCompleted }: { onClose: () => void; onCompleted: () => void }) {
  const [attempt, setAttempt] = useState(0);
  const [prompt, setPrompt] = useState<GhSignInPrompt | null>(null);
  const [error, setError] = useState<string | null>(null);
  const callbacks = useRef({ onClose, onCompleted });
  useEffect(() => {
    callbacks.current = { onClose, onCompleted };
  });

  useEffect(() => {
    let closed = false;
    const request = nextRequestId();
    const channel = new Channel<GhSignInPrompt>();
    channel.onmessage = (next) => {
      if (!closed) setPrompt(next);
    };
    call(commands.ghSignIn(request, channel)).then(
      () => {
        if (closed) return;
        callbacks.current.onCompleted();
        callbacks.current.onClose();
      },
      (e: unknown) => {
        if (!closed && !isCancelled(e)) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      closed = true;
      void commands.cancelRequest(request);
    };
  }, [attempt]);

  const retry = () => {
    setPrompt(null);
    setError(null);
    setAttempt((n) => n + 1);
  };

  const copyAndOpen = async (next: GhSignInPrompt) => {
    await copyText(next.code);
    await openExternalUrl(next.url);
  };

  return (
    <Dialog
      open
      onClose={onClose}
      title={tx("Sign In to GitHub")}
      width={420}
      buttons={[
        ...(error ? [{ label: "Retry", role: "default" as const, onClick: retry }] : []),
        { label: "Cancel", role: "cancel" as const, onClick: onClose },
      ]}
    >
      <div className={styles.body}>
        {error ? (
          <p className={styles.error} role="alert">
            {error}
          </p>
        ) : prompt ? (
          <>
            <p className={styles.hint}>
              <T>Enter this code in your browser:</T>
            </p>
            <code className={clsx(styles.code, selectableText)}>{prompt.code}</code>
            <Button variant="primary" icon="external-link" data-autofocus onClick={() => void copyAndOpen(prompt)}>
              Copy Code and Open Browser
            </Button>
            <span className={styles.waiting}>
              <Spinner size={12} /> <T>Waiting for the browser…</T>
            </span>
          </>
        ) : (
          <span className={styles.waiting}>
            <Spinner size={12} /> <T>Asking GitHub for a code…</T>
          </span>
        )}
      </div>
    </Dialog>
  );
}
