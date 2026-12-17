import { expect, type Page, test } from "@playwright/test";
import { pageView } from "./nav";

// 계획 87-7: 사용량 계량. Rust 테스트(`crates/orbivisord/tests/web.rs`)가 두 노드에서 VM을 1 vCPU로 켜고 vCPU 1 → 2, 메모리
// 256 → 512 → 384 MiB, 볼륨 늘림·바꿈, 마이그레이션을 CLI·API로 한 뒤 이 spec을 두 번 부른다.
// - `live`(지우기 전): VM 모니터 › 사용량의 vCPU 계단(1 → 2)과 바뀐 곳 판
// - `deleted`(지운 뒤): `/usage`의 지운 VM 줄·합계 줄·내보내기(화면 질의 그대로 CSV)·지운 VM 서랍, 붙지 않은 볼륨 탭
// 장부 값(구간·디스크 크기·바이트 같은 내보내기)은 Rust 테스트가 API로 본다.
const user = process.env.ORBIVISOR_USER ?? "admin";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
const vm = process.env.ORBIVISOR_VM ?? "";
const stage = process.env.ORBIVISOR_STAGE ?? "";
if (!password || !vm || !stage) {
  throw new Error(
    "Set ORBIVISOR_PASSWORD, ORBIVISOR_VM and ORBIVISOR_STAGE (the Rust test sets them).",
  );
}

async function signIn(page: Page) {
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/);
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: /( cluster|^Dashboard)$/ })).toBeVisible();
}

test("shows a running VM's allocation steps and who changed them", async ({ page }) => {
  test.skip(stage !== "live");
  await signIn(page);
  await page.goto(`/vms/${vm}?tab=monitor`);
  const panel = page.getByRole("tabpanel", { name: "Monitor" });
  await panel.getByRole("radio", { name: "Usage" }).click();
  await expect(page).toHaveURL(/view=usage/);
  const lane = panel.getByRole("img", { name: /^vCPU: / });
  await expect(lane).toBeVisible();
  const steps = (await lane.getAttribute("aria-label")) ?? "";
  // 1 vCPU 구간이 2 vCPU 구간보다 앞이다(연도 포함 절대 시각, 다시 켜는 사이는 꺼짐 빗금).
  expect(steps).toMatch(
    /^vCPU: 1 vCPU( \(powered off\))? from \d{4}-\d{2}-\d{2} \d{2}:\d{2} to .*; 2 vCPU( \(powered off\))? from \d{4}-/,
  );
  await panel
    .getByRole("button", { name: /^Changed \d{4}-\d{2}-\d{2} \d{2}:\d{2}: vCPU 1 → 2$/ })
    .click();
  const card = page.getByRole("dialog", { name: "vCPU 1 → 2" });
  await expect(card).toContainText(/When\d{4}-\d{2}-\d{2}/);
  await page.keyboard.press("Escape");
  // 메모리 계단: 256 MiB → 512 MiB → 384 MiB
  const memory = panel.getByRole("img", { name: /^Memory: / });
  expect((await memory.getAttribute("aria-label")) ?? "").toMatch(
    /^Memory: 256 MiB.*; 512 MiB.*; 384 MiB/,
  );
});

test("keeps a deleted VM in the usage table, its export and drawer", async ({ page }) => {
  test.skip(stage !== "deleted");
  await signIn(page);
  await page.goto("/usage?period=1h");
  const table = page.getByRole("table", { name: "By VM" });
  // 지운 VM은 거르기 체크 전에는 없다(VM별은 화면 보기다 — 계획 110-7).
  await expect(pageView(page, "By VM")).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("main").getByText("No VM usage in this period.")).toBeVisible();
  await page.getByRole("checkbox", { name: "Include deleted VMs" }).click();
  const row = table.getByRole("row").filter({ hasText: vm }).first();
  await expect(row.getByText("deleted", { exact: true })).toBeVisible();
  await expect(table.getByText("Total of 1 VM")).toBeVisible();

  // 내보내기는 화면 질의 그대로(지운 VM 포함)이고 그 VM 줄이 있다.
  await page.getByRole("button", { name: "Export this table" }).click();
  const href = await page.getByRole("menuitem", { name: "CSV" }).getAttribute("href");
  expect(href).toContain("include=deleted");
  await page.keyboard.press("Escape");
  const csv = await page.request.get(href!);
  expect(csv.ok()).toBe(true);
  const lines = (await csv.text()).trim().split("\n");
  expect(lines[0]).toMatch(/^period_from,period_until,tz,vm,name,/);
  expect(lines.some((l) => l.includes(`,${vm},`) && l.includes(",true,false,"))).toBe(true);

  // 지운 VM은 넓은 서랍으로 같은 계단을 본다.
  await row.getByRole("button", { name: vm, exact: true }).click();
  const drawer = page.getByRole("dialog", { name: `Usage of ${vm}` });
  await expect(drawer.getByText("A deleted VM — its usage stays in the ledger.")).toBeVisible();
  await expect(drawer.getByRole("img", { name: /^vCPU: 1 vCPU.*; 2 vCPU/ })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(drawer).toBeHidden();

  // 뗀 볼륨 `data`는 붙지 않은 볼륨에 있다.
  await pageView(page, "Unattached volumes").click();
  await expect(
    page.getByRole("table", { name: "Unattached volumes" }).getByText("data", { exact: true }),
  ).toBeVisible();
});
