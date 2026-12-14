import { expect, type Page, test } from "@playwright/test";
import { openItem } from "./nav";

// 계획 94: 가짜 GPU 노드(Rust 테스트가 `[test] gpu_root`로 드라이버 고정물 `sysfs-t4-mdev`를 보게 함 — T4 하나, vGPU 형식
// T4-1B·T4-8Q)에서 GPU 화면이 노드 장치를 보이고, vGPU 풀 `t4`(T4-1B)를 만들고, 클러스터 기본 이동 정책을 "restart"로 고른 뒤
// VM 빌더의 GPU 칸(GPU를 알린 노드가 있을 때만 보임)으로 GPU VM `ml`을 꺼진 채 만들어 VM GPU 탭에서 청구를 본다. 풀·설정·VM의
// 저장된 값은 Rust 테스트(`crates/orbivisord/tests/web.rs`)가 본다.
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

test.use({ locale: "en-US" });

test("makes a vGPU pool and a GPU VM on a fake GPU node", async ({ page }) => {
  await signIn(page);

  // GPU 화면: 노드 GPU 루프가 가짜 sysfs에서 찾은 T4가 장치 표에 있다(첫 표본까지 몇 초)
  await page.goto("/gpu");
  await expect(page.getByRole("heading", { level: 1, name: "GPU" })).toBeVisible();
  await expect(
    page.getByRole("table", { name: "GPUs" }).getByRole("row", { name: /0000:3b:00\.0/ }),
  ).toBeVisible({ timeout: 30_000 });

  // vGPU 풀: 모델을 고르면 찾은 형식이 체크 상자로 나온다. 미리 보기가 장치 하나를 보인다.
  await page.getByRole("button", { name: "Create pool" }).click();
  const dialog = page.getByRole("dialog", { name: "Create GPU pool" });
  await dialog.getByLabel("Name").fill("t4");
  await dialog.getByRole("radio", { name: /^vGPU/ }).click();
  await dialog.getByLabel("GPU or NPU model").selectOption("10de:1eb8");
  await dialog.getByRole("checkbox", { name: "T4-1B" }).check();
  await dialog.getByRole("button", { name: "Preview" }).click();
  await expect(dialog.getByText("1 device on node1")).toBeVisible();
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("listitem", { name: "t4" })).toBeVisible();

  // 클러스터 기본 이동 정책(admin)
  const policy = page.getByRole("combobox", { name: "Cluster default" });
  await policy.selectOption("restart");
  await expect(page.getByText(/starts on another node with room for its GPU/)).toBeVisible();

  // VM 빌더의 GPU 칸: 풀을 고르면 첫 프로필이 골라진다
  await openItem(page, "Virtual machines");
  await page.getByRole("link", { name: "Create VM", exact: true }).click();
  await page.getByRole("button", { name: "Change", exact: true }).click();
  await page.getByRole("button", { name: /^Blank VM/ }).click();
  await expect(page).toHaveURL(/\/vms\/-new\?purpose=blank$/);
  await page.getByLabel("Name", { exact: true }).fill("ml");
  await page.getByRole("button", { name: /^GPU: / }).click();
  const gpu = page.getByRole("dialog", { name: "GPU" });
  await gpu.getByLabel("GPU pool").selectOption("t4");
  await expect(gpu.getByLabel("Profile")).toHaveValue("T4-1B");
  await gpu.getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("button", { name: /^GPU: T4-1B/ })).toBeVisible();
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await expect(page).toHaveURL(/\/vms\/ml$/, { timeout: 60_000 });

  // VM GPU 탭: 청구가 보인다(꺼진 VM이라 배정은 없다)
  await page.getByRole("tab", { name: "GPU" }).click();
  await expect(page.getByRole("list", { name: "Requests" })).toContainText("T4-1B");
});
