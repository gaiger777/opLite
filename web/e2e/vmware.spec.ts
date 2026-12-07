import { readFile } from "node:fs/promises";

import { expect, type Locator, type Page, test } from "@playwright/test";
import { openItem, openPageTab } from "./nav";

// 계획 72·80-7: 이전·가져오기의 VMware 원본으로 따뜻한 이전을 끝까지 한다 — 원본 연결 더하기(지문을 보고 믿기) → 새 이전
// 마법사(VMware 카드 → 연결 → 나무에서 web01 고르기 → 네트워크 둘·기본 풀·켜지 않기 → 방식·일정 → 미리 확인) → 시작 → 동기화 중 → 전환 → 끝남·실제 내린 시간 → VM 링크. 그 VM을 메뉴의
// "OVA로 내보내기…"로 내보내 내려받은 파일이 ustar(OVA)인지 본다. 가짜 vSphere·클러스터·풀은 Rust 테스트
// (`crates/orbivisord/tests/web.rs`)가 준비하고 끝난 뒤 원본·대상을 확인한다.
const user = process.env.ORBIVISOR_USER ?? "admin";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
const pool = process.env.ORBIVISOR_POOL ?? "";
/** VMware 네트워크 둘을 잇는 우리 네트워크(브리지 — VM은 켜지 않는다) */
const network = process.env.ORBIVISOR_NETWORK ?? "";
const vsphere = {
  host: process.env.ORBIVISOR_VSPHERE_HOST ?? "",
  port: process.env.ORBIVISOR_VSPHERE_PORT ?? "",
  user: process.env.ORBIVISOR_VSPHERE_USER ?? "",
  password: process.env.ORBIVISOR_VSPHERE_PASSWORD ?? "",
  fingerprint: process.env.ORBIVISOR_VSPHERE_FINGERPRINT ?? "",
};
if (!password || !pool || !network || !vsphere.host || !vsphere.fingerprint) {
  throw new Error(
    "Set ORBIVISOR_PASSWORD, ORBIVISOR_POOL, ORBIVISOR_NETWORK and ORBIVISOR_VSPHERE_* (the Rust test sets them).",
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

/** 이전 묶음의 화면 하나(합친 목록·원본 연결은 "Migrate & import" 항목의 화면 안 탭, 계획 80-7) */
async function migrateView(page: Page, view: "Migrate & import" | "Source connections") {
  await openItem(page, "Migrate & import");
  await openPageTab(page, "Migrate & import", view);
}

test("migrates a running VMware VM warm, cuts it over and exports it as OVA", async ({ page }) => {
  await signIn(page);

  // ① 원본(빠른 카드 — CX-8): 지문 없이 연결하면 카드 안에 인증서 지문이 보이고, 믿는다고 체크하면 저장한다. 이름·포트는
  // 자동 칩을 눌러 고친다.
  await migrateView(page, "Source connections");
  await page.getByRole("button", { name: "Connect vCenter or ESXi" }).click();
  const add = page.getByRole("form", { name: "Connect a vCenter or ESXi" });
  await add.getByLabel("Host", { exact: true }).fill(vsphere.host);
  await add.getByRole("button", { name: /^Name: / }).click();
  await add.getByLabel("Name", { exact: true }).fill("vc1");
  await add.getByRole("button", { name: /^Port: / }).click();
  await add.getByLabel("Port", { exact: true }).fill(vsphere.port);
  await add.getByLabel("User", { exact: true }).fill(vsphere.user);
  await add.getByLabel("Password", { exact: true }).fill(vsphere.password);
  await add.getByRole("button", { name: /^Create/ }).click();
  await expect(add.getByText(vsphere.fingerprint)).toBeVisible();
  await add.getByRole("checkbox", { name: /trust this certificate/ }).click();
  await add.getByRole("button", { name: /^Create/ }).click();
  const sources = page.getByRole("table", { name: "Source connections" });
  await expect(sources.getByRole("row", { name: /vc1/ })).toContainText("Connected");

  // ② 작성기(CX-10): [원본] VMware 카드 → [연결] → [VM] 나무에서 Prod 폴더의 web01 → [네트워크]·[데이터스토어](기본 풀) →
  // [대상 기본값] 켜지 않기 → [계획 이름] → rail의 미리 확인(초안이 생김) → 시작
  await migrateView(page, "Migrate & import");
  await page.getByRole("link", { name: "New migration" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "New migration" })).toBeVisible();
  const panel = async (title: string) => {
    await page.getByRole("button", { name: new RegExp(`^${title}:`) }).click();
    return page.getByRole("dialog", { name: new RegExp(`^${title}`) });
  };
  const apply = (dialog: Locator) => dialog.getByRole("button", { name: "Apply" }).click();
  await (await panel("Source")).getByRole("option", { name: /^VMware vCenter · ESXi/ }).click();
  await (await panel("Source connection")).getByRole("option", { name: /^vc1/ }).click();
  const pick = await panel("VMs");
  await pick
    .getByRole("navigation", { name: "Inventory" })
    .getByRole("button", { name: /^Prod/ })
    .click();
  await pick
    .getByRole("table", { name: "Source VMs" })
    .getByRole("checkbox", { name: "web01" })
    .check();
  await page.keyboard.press("Escape");
  const nets = await panel("Networks");
  await nets.getByLabel("VM Network", { exact: true }).selectOption(network);
  await nets.getByLabel("dvpg-web", { exact: true }).selectOption(network);
  await apply(nets);
  const stores = await panel("Datastores");
  await stores.getByLabel("Default pool", { exact: true }).selectOption(pool);
  await apply(stores);
  const options = await panel("Target defaults");
  await options.getByRole("checkbox", { name: /^Start the new VM after cutover/ }).uncheck();
  await apply(options);
  const name = await panel("Migration plan name");
  await name.getByLabel("Migration plan name", { exact: true }).fill("wave1");
  await apply(name);
  await expect(page.getByText(/^The check saved draft plan wave1/).first()).toBeVisible({
    timeout: 60_000,
  });
  const check = await panel("Check");
  await expect(
    check.getByRole("table", { name: "Check results" }).getByRole("row", { name: /web01/ }),
  ).not.toContainText("Blocked");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Start migration" }).click();
  await expect(page).toHaveURL(/\/vmware-migrations\/wave1$/);

  // ③ 전체 복사 뒤 동기화 중 → 전환(대화상자가 원본 처리를 알린다) → 끝남
  const table = page.getByRole("table", { name: "wave1" });
  const row = table.getByRole("row", { name: /web01/ });
  await expect(row).toContainText("Syncing", { timeout: 120_000 });
  await table.getByRole("checkbox", { name: "Select web01" }).check();
  await page.getByRole("button", { name: "Cut over", exact: true }).click();
  const confirm = page.getByRole("alertdialog", { name: "Cut over 1 VM?" });
  await expect(confirm).toContainText("shut down through VMware Tools");
  await expect(confirm).toContainText("Source NICs stay disconnected at power-on");
  await confirm.getByRole("button", { name: "Cut over", exact: true }).click();
  await expect(row).toContainText("Done", { timeout: 120_000 });
  await expect(row).toContainText("(actual)");
  await page.getByRole("button", { name: "Open web01" }).click();
  const drawer = page.getByRole("dialog", { name: "web01" });
  await expect(drawer).toContainText("Downtime");
  await expect(drawer).toContainText("Disconnected at power-on (protected)");
  await page.keyboard.press("Escape");

  // ④ VM 링크 → VM 상세 ⋯ "Export as OVA…" → 내보내기 보기의 빠른 카드(CX-9) → 준비됨 → 내려받기(ustar)
  await table.getByRole("link", { name: "web01", exact: true }).click();
  await expect(page).toHaveURL(/\/vms\/web01/);
  await page.getByRole("button", { name: "Actions for web01", exact: true }).click();
  await page.getByRole("menuitem", { name: "Export as OVA…", exact: true }).click();
  await expect(page).toHaveURL(/\/vm-exports/);
  const dialog = page.getByRole("form", { name: "Export web01 as OVA" });
  await dialog.getByRole("button", { name: /^Pool: / }).click();
  await dialog.getByLabel("Pool", { exact: true }).selectOption({ label: `${pool} (dir)` });
  await dialog.getByLabel("Name", { exact: true }).fill("web01-ova");
  await dialog.getByRole("button", { name: "Export", exact: true }).click();
  await expect(dialog).toBeHidden();
  const exports = page.getByRole("table", { name: "Exports" });
  await expect(exports.getByRole("row", { name: /web01-ova/ })).toContainText("Ready", {
    timeout: 120_000,
  });
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    exports.getByRole("button", { name: "Download web01-ova" }).click(),
  ]);
  // 파일 이름은 VM 이름(`{VM}.ova`)
  expect(download.suggestedFilename()).toBe("web01.ova");
  const bytes = await readFile(await download.path());
  // ustar 머리: 첫 항목은 OVF 서술자, 257번째 바이트부터 "ustar"
  expect(bytes.subarray(257, 262).toString()).toBe("ustar");
  expect(bytes.subarray(0, 100).toString().replace(/\0+$/, "")).toMatch(/\.ovf$/);
});
