import { expect, type Page, test } from "@playwright/test";
import { openItem, pageView } from "./nav";

// 계획 85-8: 홈에서 출발해 자주 하는 일 셋을 진단 §5의 누르는 횟수로 한다(Rust 테스트가 실패한 받기 작업·풀 `local`과
// 디스크 `s-disk`를 미리 만든다). 실패 원인 보기 3번(활동 → 작업 탭 → "실패" 칩 — 원인 한 줄이 줄에 보임, 계획 110-8부터
// 작업은 활동의 탭), 풀 서랍 2번(스토리지 → 행 이름), 경보 규칙 끄기 3번(경보 → 규칙 → 줄 스위치). 규칙이 정말
// 꺼졌는지는 Rust 테스트가 본다.
const user = process.env.ORBIVISOR_USER ?? "admin";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
if (!password) {
  throw new Error("Set ORBIVISOR_PASSWORD (the Rust test sets it).");
}

async function signIn(page: Page) {
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/);
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: /( cluster|^Dashboard)$/ })).toBeVisible();
}

/** 화면 안에서 누른 횟수(사이드바 접힌 묶음 펼치기는 창 높이 탓이라 세지 않는다 — `openItem`은 1번) */
function clicks(page: Page) {
  let n = 0;
  return {
    async item(name: string, tab?: string) {
      await openItem(page, name, tab);
      n += tab ? 2 : 1;
    },
    async click(target: ReturnType<Page["getByRole"]>) {
      await target.click();
      n += 1;
    },
    get count() {
      return n;
    },
  };
}

test("finds the failed task from its chip with the reason on the row", async ({ page }) => {
  await signIn(page);
  const c = clicks(page);
  // 작업은 활동 항목의 화면 탭이다(계획 110-8 — 사이드바 활동 → 탭 작업)
  await c.item("Activity", "Tasks");
  await expect(page.getByRole("heading", { level: 1, name: "Tasks" })).toBeVisible();
  await c.click(page.getByRole("button", { name: /^Failed\s*1$/ }));
  await expect(page).toHaveURL(/status=failed/);
  // 실패한 받기 줄 하나와 그 원인(첫 줄)이 서랍을 열지 않아도 보인다
  const row = page.getByRole("row").filter({ hasText: "broken-image" });
  await expect(row).toHaveCount(1);
  await expect(row).toContainText(/127\.0\.0\.1:9|connect|refused/i);
  expect(c.count).toBe(3);
});

test("opens a pool in its drawer from the list, by address and goes back", async ({ page }) => {
  await signIn(page);
  const c = clicks(page);
  await c.item("Storage");
  await expect(page.getByRole("heading", { level: 1, name: "Storage pools" })).toBeVisible();
  // 줄의 주 동작은 이름 단추다(계획 110-6 — "열기" 단추를 뺌)
  await c.click(page.getByRole("button", { name: "local", exact: true }));
  const sheet = page.getByRole("dialog", { name: "local" });
  await expect(sheet).toBeVisible();
  await expect(page).toHaveURL(/[?&]pool=local\b/);
  expect(c.count).toBe(2);
  await sheet.getByRole("tab", { name: "Disks", exact: true }).click();
  await expect(sheet.getByText("s-disk", { exact: true })).toBeVisible();
  // 뒤로 가기는 서랍을 닫고 목록에 남는다
  await page.goBack();
  await expect(sheet).toBeHidden();
  await expect(page).not.toHaveURL(/pool=/);
  // 주소로 바로 열린다
  await page.goto("/storage-pools?pool=local");
  await expect(page.getByRole("dialog", { name: "local" })).toBeVisible();
});

test("turns off an alert rule with its row switch", async ({ page }) => {
  await signIn(page);
  const c = clicks(page);
  await c.item("Alerts");
  // 규칙은 경보 화면의 보기다(계획 116 보기 고르기)
  await c.click(pageView(page, "Rules"));
  const on = page.getByRole("switch", { name: /^Turn on /, checked: true }).first();
  await expect(on).toBeVisible();
  const name = (await on.getAttribute("aria-label"))!.replace(/^Turn on /, "");
  await c.click(on);
  await expect(page.getByText(`Turned off the rule "${name}".`)).toBeVisible();
  const off = page.getByRole("switch", { name: `Turn on ${name}`, exact: true });
  await expect(off).not.toBeChecked();
  expect(c.count).toBe(3);
  // 다시 읽어도 꺼져 있다
  await page.reload();
  await expect(
    page.getByRole("switch", { name: `Turn on ${name}`, exact: true }),
  ).not.toBeChecked();
});
