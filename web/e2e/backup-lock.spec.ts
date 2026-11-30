import { expect, type Page, test } from "@playwright/test";
import { openItem } from "./nav";

// 계획 78: 백업 잠금. 다 만든 백업 하나를 상세 서랍에서 손으로 잠그고(이름을 쳐서 확인), 그 백업의 ⋯ 메뉴에서 "지우기"가
// 꺼지고 까닭(언제까지·왜)이 보이는지 본다. 잠금은 풀 수 없으므로 시험이 끝난 뒤에도 남는다 — 버리는 클러스터에서 돌린다.
// 백업은 Rust 테스트(`crates/orbivisord/tests/web.rs`)가 준비해 이름을 넘긴다(QEMU 없이 FakeStorage 백업이어도 된다).
const user = process.env.ORBIVISOR_USER ?? "admin";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
/** 잠글 `ready` 백업 이름 */
const backup = process.env.ORBIVISOR_BACKUP ?? "";
if (!password || !backup) {
  throw new Error("Set ORBIVISOR_PASSWORD and ORBIVISOR_BACKUP (the Rust test sets them).");
}

async function signIn(page: Page) {
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/);
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
}

test.use({ locale: "en-US" });

test("locks a backup by hand and the delete action turns off with the reason", async ({ page }) => {
  await signIn(page);
  await openItem(page, "Backup & recovery", "Backups");

  // 상세 서랍 › 잠그기(하루) — 확인 문구는 백업 이름
  await page.getByRole("button", { name: `Details of ${backup}` }).click();
  const sheet = page.getByRole("dialog", { name: `Backup ${backup}` });
  await expect(sheet.getByText("Not locked. This backup can be deleted now.")).toBeVisible();
  await sheet.getByRole("button", { name: "Lock", exact: true }).click();
  const dialog = page.getByRole("alertdialog", { name: `Lock ${backup}` });
  await expect(dialog.getByText("A lock cannot be shortened or removed.")).toBeVisible();
  await dialog.getByLabel("Days (1–3650)").fill("1");
  await dialog.getByLabel(`Type ${backup} to confirm`).fill(backup);
  await dialog.getByRole("button", { name: "Lock", exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(sheet.getByText(/^Locked until .+ · locked by hand \(/)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(sheet).toBeHidden();

  // 표: 자물쇠, ⋯ 메뉴의 지우기는 꺼지고 까닭이 보인다.
  const row = page.getByRole("row").filter({ hasText: backup });
  await expect(row.locator("[data-lock=manual]")).toHaveAttribute("title", /^Locked until /);
  await page.getByRole("button", { name: `Actions for ${backup}` }).click();
  const remove = page.getByRole("menuitem", { name: `Delete backup ${backup}` });
  await expect(remove).toHaveAttribute("aria-disabled", "true");
  await expect(remove).toContainText("nobody can delete it while it is locked");
  if (process.env.ORBIVISOR_SCREENSHOTS) {
    await page.screenshot({ path: `${process.env.ORBIVISOR_SCREENSHOTS}/backup-lock.png` });
  }
});
