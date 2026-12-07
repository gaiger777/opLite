import { expect, test } from "@playwright/test";
import { openItem } from "./nav";

// 계획 83: admin이 개요 › 폴더에서 공간 team-a를 만들고, 자원 추가로 VM r1·네트워크 lan·풀 local을 옮기고(미리 보기), 그룹
// team-a-ops에 추천 역할 "공간 운영자"를 권한 한 번으로 준 뒤, 사용자로 확인으로 alice가 그 VM을 켤 수 있는 근거를 본다. 옛 폴더
// 주소는 넘어온다. 그다음 alice(전역 역할 없음 — 그룹으로 위임 받음)로 다시 로그인해 r1의 켜기 단추가 보이고, 눌러 서버가
// 받는지(202) 본다. 클러스터·VM·네트워크·풀·사용자·그룹은 Rust 테스트(`crates/orbivisord/tests/web.rs`)가 준비하고 결과(r1이
// 켜짐)도 본다.
const user = process.env.ORBIVISOR_USER ?? "";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
const alicePassword = process.env.ORBIVISOR_ALICE_PASSWORD ?? "";
if (!user || !password || !alicePassword) {
  throw new Error(
    "Set ORBIVISOR_USER, ORBIVISOR_PASSWORD and ORBIVISOR_ALICE_PASSWORD (the Rust test sets them).",
  );
}

test.use({ locale: "en-US" });

test("an admin groups a team's resources in a workspace and grants access once", async ({
  page,
}) => {
  await page.goto("/login");
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: /( cluster|^Dashboard)$/ })).toBeVisible();

  await openItem(page, "Folders");
  await expect(page.getByRole("heading", { name: "Folders", level: 1 })).toBeVisible();
  const tree = page.getByRole("tree", { name: "Folder tree" });
  await expect(tree.getByRole("treeitem", { name: "Cluster (root)" })).toBeVisible();

  // 새 공간
  await page.getByRole("button", { name: "New workspace" }).click();
  const create = page.getByRole("dialog", { name: "Create a workspace" });
  await create.getByLabel("Name").fill("team-a");
  await create.getByRole("button", { name: /^Create/ }).click();
  // 빠른 카드(만들기 개편 CX-5)는 만든 뒤 제자리에 남는다 — 알림을 보고 나무에서 그 공간을 고른다
  await expect(page.getByText("Created folder /team-a.").first()).toBeVisible();
  await page.keyboard.press("Escape");
  await tree.getByRole("treeitem", { name: /^team-a/ }).click();
  await expect(page.getByRole("heading", { name: "team-a", level: 2 })).toBeVisible();
  await expect(tree.getByRole("treeitem", { name: /^team-a/ })).toHaveAttribute(
    "aria-selected",
    "true",
  );

  // 자원 추가: VM·네트워크·풀을 함께, 미리 보기를 거쳐
  await page.getByRole("button", { name: "Add resources" }).click();
  const add = page.getByRole("dialog", { name: "Add resources to team-a" });
  await add.getByRole("checkbox", { name: "Choose r1" }).check();
  await add.getByRole("checkbox", { name: "Choose lan" }).check();
  await add.getByRole("checkbox", { name: "Choose local" }).check();
  await expect(add.getByText("3 chosen — 1 VM · 1 network · 1 pool")).toBeVisible();
  await add.getByRole("button", { name: "Move 3" }).click();
  await expect(add).toBeHidden();
  const table = page.getByRole("table", { name: "team-a" });
  await expect(table.getByRole("link", { name: "r1" })).toBeVisible();
  await expect(table.getByRole("button", { name: "lan", exact: true })).toBeVisible();
  await expect(table.getByRole("button", { name: "local" })).toBeVisible();

  // 권한 주기: 이름으로 그룹을 찾고, 추천 역할을 만들어 공간 운영자를 준다.
  await page.getByRole("tab", { name: "Access" }).click();
  await page.getByRole("button", { name: "Grant access" }).click();
  const grant = page.getByRole("dialog", { name: "Grant access on /team-a" });
  await grant.getByRole("combobox", { name: "Find users and groups" }).fill("team");
  await grant.getByRole("option", { name: /team-a-ops/ }).click();
  await grant.getByRole("button", { name: "Create suggested roles" }).click();
  await grant.getByRole("radio", { name: /^Workspace operator/ }).click();
  await expect(grant.getByText(/team-a-ops \(1 member\) get Workspace operator on/)).toBeVisible();
  await grant.getByRole("button", { name: "Grant 1" }).click();
  await expect(grant).toBeHidden();
  const here = page.getByRole("list", { name: "Granted here" });
  await expect(here.getByText("team-a-ops")).toBeVisible();

  // 사용자로 확인: alice는 그룹에서 VM 켜기·끄기를 받는다.
  await page.getByRole("button", { name: /Check access as/ }).click();
  const check = page.getByRole("dialog", { name: /can do in \/team-a/ });
  await check.getByRole("combobox", { name: "User to check" }).fill("al");
  await check.getByRole("option", { name: /alice/ }).click();
  await expect(check.getByRole("heading", { name: "What alice can do in /team-a" })).toBeVisible();
  await expect(check.getByRole("listitem").filter({ hasText: "Start and stop VMs" })).toContainText(
    "group team-a-ops · space-operator",
  );
  await check.getByRole("button", { name: "Close" }).first().click();

  // 옛 폴더 보기 주소는 통합 화면으로 넘어온다.
  await page.goto("/vm-folders");
  await expect(page).toHaveURL(/\/inventory\?kind=vm$/);

  // alice(위임 받은 사용자)로: 공간 안 VM r1의 켜기 단추가 보이고, 누르면 서버가 받는다(403이 아니라 202).
  await page.getByRole("button", { name: /^Account/ }).click();
  await page.getByRole("menuitem", { name: "Sign out" }).click();
  await expect(page).toHaveURL(/\/login/);
  await page.getByLabel("Username").fill("alice");
  await page.getByLabel("Password").fill(alicePassword);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: /( cluster|^Dashboard)$/ })).toBeVisible();
  await openItem(page, "Virtual machines");
  await page.getByRole("link", { name: "r1", exact: true }).click();
  await expect(page.getByRole("heading", { name: "r1" })).toBeVisible();
  await expect(page.getByTestId("vm-phase")).toHaveText("Stopped");
  const start = page.getByRole("button", { name: "Start", exact: true });
  await expect(start).toBeEnabled();
  const [answer] = await Promise.all([
    page.waitForResponse(
      (r) => r.request().method() === "POST" && /\/vms\/[^/]+\/actions\/start$/.test(r.url()),
    ),
    start.click(),
  ]);
  expect(answer.status()).toBe(202);
  await expect(page.getByTestId("vm-phase")).toHaveText("Running", { timeout: 60_000 });
});
