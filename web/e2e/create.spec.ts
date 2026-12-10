import { expect, type Page, test } from "@playwright/test";

// 만들기 개편 CX-13: 누르는 횟수. 홈에서 머리 "+"(만들기 판) → "net" Enter로 네트워크 작성기를 열고 종류만 VXLAN으로 바꿔
// 만든다(이름·VNI는 자동), 같은 판에서 "vol" Enter로 볼륨 빠른 카드를 열고 Enter 한 번으로 만든다(이름·크기·풀은 자동). Rust
// 테스트가 풀 `local`을 미리 만들고, 끝난 뒤 네트워크 하나와 볼륨 하나가 생겼는지 본다. 처음 설정 도우미의 네트워크 단계
// (`?create=1&setup=network`)는 작성기 서랍에 단계 띠를 보이고, 만들면 도우미(설정 화면)로 돌아간다 — 네트워크가 하나 더 생긴다.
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

/** 누른 횟수(키는 세지 않는다 — Enter·글자 치기) */
function clicks() {
  let n = 0;
  return {
    async click(target: ReturnType<Page["getByRole"]>) {
      await target.click();
      n += 1;
    },
    get count() {
      return n;
    },
  };
}

/** 머리 "+" → 판에서 `query`를 치고 Enter(첫 결과) */
async function launch(page: Page, c: ReturnType<typeof clicks>, query: string) {
  await c.click(page.getByRole("button", { name: "Create new" }));
  const launcher = page.getByRole("dialog", { name: "Create" });
  await expect(launcher.getByRole("combobox", { name: "What to create" })).toBeFocused();
  await page.keyboard.type(query);
  await page.keyboard.press("Enter");
  await expect(launcher).toBeHidden();
}

test("creates a network from home with the + launcher in three clicks", async ({ page }) => {
  await signIn(page);
  const c = clicks();
  await launch(page, c, "net");
  await expect(page).toHaveURL(/\/networks/);
  const sheet = page.getByRole("dialog", { name: "Create a network" });
  await expect(sheet).toBeVisible();
  // 판에서 작성기까지 한 번
  expect(c.count).toBe(1);
  // 이 노드에는 알린 브리지가 없을 수 있다 — 종류를 VXLAN으로(패널 → 카드), 이름·VNI는 자동 칩 그대로
  await c.click(sheet.getByRole("button", { name: /^Type/ }));
  const types = page.getByRole("dialog", { name: /^Type/ });
  await c.click(types.getByRole("option", { name: /^VXLAN/ }));
  await expect(types).toBeHidden();
  await expect(sheet.getByRole("button", { name: /^VNI and MTU: VNI \d+/ })).toBeVisible();
  // 만들기는 ⌘/Ctrl+Enter(입력 칸 밖에서도)
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(sheet).toBeHidden();
  // 만든 뒤 "열기"(기본): 그 네트워크의 서랍(`?network=`)
  await expect(page).toHaveURL(/[?&]network=/);
  await expect(page.getByRole("dialog")).toContainText("VXLAN");
  expect(c.count).toBe(3);
});

test("creates a volume with one Enter on the quick card the launcher opens", async ({ page }) => {
  await signIn(page);
  const c = clicks();
  await launch(page, c, "vol");
  await expect(page).toHaveURL(/\/volumes/);
  const card = page.getByRole("form", { name: "Create an empty volume" });
  await expect(card).toBeVisible();
  // 풀은 하나뿐이라 자동 칩, 이름·크기도 채워져 있다 — 첫 칸에 초점이 있어 Enter 한 번
  await expect(card.getByRole("button", { name: /Storage pool.*local/ })).toBeVisible();
  await expect(card.getByRole("textbox").first()).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("row").filter({ hasText: /data-\d+/ })).toHaveCount(1);
  expect(c.count).toBe(1);
});

test("opens a network sheet from the setup guide with the step shown and goes back", async ({
  page,
}) => {
  await signIn(page);
  await page.goto("/settings");
  const guide = page.getByRole("region", { name: "Setup guide" });
  // 풀 `local`은 Rust 테스트가 만들어 두었다 — 앞 시험의 네트워크까지 2단계
  await expect(guide.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "2");
  await page.goto("/networks?create=1&setup=network");
  const sheet = page.getByRole("dialog", { name: "Create a network" });
  await expect(sheet).toContainText("Setup guide · step 2 of 4 — VM network");
  // 만든 뒤 고르기 없이 도우미로 돌아간다
  await expect(sheet.getByText("After creating")).toBeHidden();
  await sheet.getByRole("button", { name: /^Type/ }).click();
  const types = page.getByRole("dialog", { name: /^Type/ });
  await types.getByRole("option", { name: /^VXLAN/ }).click();
  await expect(types).toBeHidden();
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(sheet).toBeHidden();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByRole("region", { name: "Setup guide" })).toBeVisible();
});
