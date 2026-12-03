import { expect, test } from "@playwright/test";

// 계획 82-7(85-6에서 간단한 만들기 서랍 크기 확인을 더함): HA 검사 편집기로 `(link(bond0) and pool(nas)) or power_off` 검사를 만든다(공유 풀 `nas`는 Rust 테스트가 CLI로
// 만듦). 실패하면 "전원 끄기"를 고르면 새 검사는 관찰 모드로 켜지고, 안전 검사·지금 평가를 지난 뒤 저장해 목록에 "관찰" 배지와
// "관찰 중" 띠가 보이는지 본다. 저장한 spec은 Rust 테스트(`crates/orbivisord/tests/web.rs`)가 본다.
const user = process.env.ORBIVISOR_USER ?? "admin";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
if (!password) {
  throw new Error("Set ORBIVISOR_PASSWORD (the Rust test sets it).");
}

test("builds an HA check from several conditions in observe mode", async ({ page }) => {
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/);
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: /( cluster|^Dashboard)$/ })).toBeVisible();

  // 계획 85-6: 간단한 검사 만들기는 옆 서랍이다 — 1440×900에서 서랍 본문 안 스크롤이 없고 단추 줄은 본문 밖(칸을 덮지 않는다)
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/ha-checks");
  await page.getByRole("button", { name: "Create HA check" }).first().click();
  const sheet = page.getByRole("dialog", { name: "Create HA check" });
  await expect(sheet).toHaveAttribute("data-slot", "create-sheet");
  const body = sheet.locator("[data-slot=create-sheet-body]");
  await expect(body.getByLabel("Name", { exact: true })).toBeVisible();
  expect(await body.evaluate((el) => el.scrollHeight - el.clientHeight)).toBeLessThanOrEqual(0);
  const footer = sheet.locator("[data-slot=create-sheet-footer]");
  const [bodyBox, footerBox] = [await body.boundingBox(), await footer.boundingBox()];
  expect(bodyBox!.y + bodyBox!.height).toBeLessThanOrEqual(footerBox!.y + 1);
  await footer.getByRole("button", { name: "Cancel" }).click();
  await expect(sheet).toBeHidden();
  // 나머지는 기본 창 크기(Desktop Chrome 1280×720)로
  await page.setViewportSize({ width: 1280, height: 720 });

  await page.getByRole("link", { name: "Create with several conditions" }).click();
  await expect(
    page.getByRole("heading", { name: "New HA check (several conditions)" }),
  ).toBeVisible();
  await page.getByLabel("Name", { exact: true }).fill("rack");
  await page.getByLabel("Condition 1: Link down Interface").fill("bond0");
  // 맨 위를 "또는"으로, 전원 꺼짐을 더하고, 링크를 "그리고" 묶음으로 감싸 풀 조건과 함께
  await page.getByRole("button", { name: "Any of these" }).click();
  await page.getByRole("button", { name: "Add a condition to the Or group" }).click();
  await page.getByLabel("Condition 2: Link down Condition type").selectOption("power_off");
  await page.getByRole("button", { name: "More for Condition 1: Link down" }).click();
  await page.getByRole("menuitem", { name: "Wrap in a group" }).click();
  await page.getByLabel("Condition 2: Link down Condition type").selectOption("pool");
  await page.getByLabel("Condition 2: Storage pool unreachable Storage pool").selectOption("nas");
  await page.getByLabel("On failure").selectOption("fence");
  await expect(page.getByRole("switch", { name: "Observe mode" })).toBeChecked();
  await page.getByLabel("Wait time (seconds)").fill("30");
  await expect(page.getByRole("region", { name: "In words" })).toContainText(
    "link bond0 is down, and",
  );
  await expect(page.getByRole("region", { name: "Safety check" })).toContainText(
    "Passed. Every combination has direct evidence.",
  );
  await page.getByText("Show as CLI").click();
  await expect(
    page.getByText(/--when '\(link\(bond0\) and pool\(nas\)\) or power_off'/),
  ).toBeVisible();
  await page.getByRole("button", { name: "Create", exact: true }).click();

  await expect(page).toHaveURL(/\/ha-checks$/);
  const table = page.getByRole("table", { name: "HA failure checks" });
  const row = table.getByRole("row", { name: /rack/ });
  await expect(row).toContainText("Observe");
  await expect(row).toContainText("Whole node");
  await expect(page.getByText(/Observing · would have acted 0 times/)).toBeVisible();
});
