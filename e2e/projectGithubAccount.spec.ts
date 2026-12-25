import type { Page } from "@playwright/test";
import type { GhProjectAccountStatus } from "../src/bindings";
import { expect, ipcCalls, stubDesktop, test } from "./fixtures";

async function openGithubSettings(page: Page) {
  const settings = "/src/features/settings/model/staging.ts";
  await page.evaluate(async (path) => (await import(/* @vite-ignore */ path)).openSettings("vcs.github"), settings);
  return page.getByRole("dialog", { name: "Settings", exact: true });
}

test("suggests and configures a project-scoped GitHub account in Settings › Version Control › GitHub", async ({
  workbench: page,
}) => {
  await stubDesktop(page);
  await page.evaluate(() => {
    let configuredAccount = "";
    const makeStatus = (): GhProjectAccountStatus => ({
      ghInstalled: true,
      accounts: [
        { login: "alice", active: true },
        { login: "alice-work", active: false },
      ],
      configuredAccount,
      effectiveAccount: configuredAccount || "alice",
      suggestedAccount: configuredAccount ? null : "alice-work",
    });
    Object.assign(window.__ipc.handlers, {
      settings_get_global: () => ({}),
      gh_project_account_status: () => makeStatus(),
      gh_set_project_account: ({ account }: { account: string }) => {
        configuredAccount = account;
        return makeStatus();
      },
    });
  });

  const dialog = await openGithubSettings(page);
  const select = dialog.getByRole("button", { name: "GitHub account" });
  await expect(select).toContainText("Automatic (alice)");
  await expect(
    dialog.getByText("Uses GitHub CLI's active account without setting GH_TOKEN in the project environment."),
  ).toBeVisible();

  await dialog.getByRole("button", { name: "Use alice-work for this project" }).click();
  await expect(select).toContainText("alice-work");
  await expect(
    dialog.getByText(
      "Passes this account's GH_TOKEN to processes started in this project (terminals, agents, Git, and run configurations).",
    ),
  ).toBeVisible();
  expect(await ipcCalls(page, "gh_set_project_account")).toEqual([{ account: "alice-work" }]);
});

test("Update failure offers project-scoped GitHub account selection", async ({ workbench: page }) => {
  await stubDesktop(page);
  await page.evaluate(async () => {
    let configuredAccount = "";
    const status = (): GhProjectAccountStatus => ({
      ghInstalled: true,
      accounts: [
        { login: "alice", active: true },
        { login: "alice-work", active: false },
      ],
      configuredAccount,
      effectiveAccount: configuredAccount || "alice",
      suggestedAccount: configuredAccount ? null : "alice-work",
    });
    Object.assign(window.__ipc.handlers, {
      vcs_branch_info: () => ({ head: "main", upstream: "origin/main", headCommit: "c1", operation: null }),
      vcs_remote: () => {
        throw {
          kind: "invalid",
          message: "remote: Repository not found.\nfatal: repository 'https://github.com/acme/private.git/' not found",
        };
      },
      gh_project_account_status: () => status(),
      gh_set_project_account: ({ account }: { account: string }) => {
        configuredAccount = account;
        return status();
      },
      settings_get_global: () => ({}),
      window_open_settings: () => {
        throw { kind: "unavailable", message: "separate settings window disabled in browser test" };
      },
    });
    const opsModule = "/src/features/vcs/ops.ts";
    const { runRemote } = await import(/* @vite-ignore */ opsModule);
    await runRemote({ op: "updateProjectBranch", rebase: false }, undefined, ["/dev/acme-api"]);
  });

  await expect(page.getByText("Update failed", { exact: true })).toBeVisible();
  await expect(page.getByText(/Repository not found/)).toBeVisible();
  await expect(page.getByText(/alice may not have access/)).toBeVisible();
  expect(await ipcCalls(page, "gh_set_project_account")).toEqual([]);
  const settingsLink = page.getByRole("button", { name: "GitHub Settings", exact: true });
  await expect(settingsLink).toBeVisible();
  if (process.env.CAPTURE_GH_AUTH_FAILURE) {
    await page.screenshot({ path: process.env.CAPTURE_GH_AUTH_FAILURE, animations: "disabled" });
  }
  await settingsLink.click();
  const dialog = page.getByRole("dialog", { name: "Settings", exact: true });
  await expect(dialog.getByRole("button", { name: "GitHub account" })).toContainText("Automatic (alice)");
  await dialog.getByRole("button", { name: "Use alice-work for this project" }).click();
  await expect(dialog.getByRole("button", { name: "GitHub account" })).toContainText("alice-work");
  expect(await ipcCalls(page, "gh_set_project_account")).toEqual([{ account: "alice-work" }]);
});
