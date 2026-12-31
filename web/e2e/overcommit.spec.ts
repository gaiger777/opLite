import { expect, type Page, test } from "@playwright/test";

// 계획 86-6: 오버커밋(할당 배율). Rust 테스트(`crates/orbivisord/tests/web.rs`)가 새 클러스터(추천값 ×4·×1로 시작)의 한도를
// CLI로 끄고, 이 노드 스레드보다 vCPU가 하나 많은 꺼진 VM(이 노드에 고정)을 만들어 둔다. 브라우저는 설정 › 일반에서 한도를
// 켜고 CPU를 ×1.0으로 정해 저장 막대의 미리 보기를 본 뒤 저장하고, 홈 노드 카드의 "할당 n / m · 물리 × 배율"을 보고, 그 VM
// 켜기가 쉬운 말 오류로 막히는 것을 본다. 노드 상세 ⋯ "노드 배율"에서 이 노드만 ×2.0으로 바꾸고(미리 보기 한 줄) 홈이 "이 노드
// ×2"를 보인다. 저장된 값과 VM이 꺼진 채인지는 Rust 테스트가 본다. QEMU를 켜지 않는다.
const user = process.env.ORBIVISOR_USER ?? "admin";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
/** 한도를 넘는 VM(이 노드에 고정, 꺼짐) */
const vm = process.env.ORBIVISOR_VM ?? "";
/** 노드 이름과 그 스레드 수(공유 스레드 — 예약·전용 없음) */
const node = process.env.ORBIVISOR_NODE ?? "";
const threads = Number(process.env.ORBIVISOR_THREADS ?? "0");
if (!password || !vm || !node || !threads) {
  throw new Error(
    "Set ORBIVISOR_PASSWORD, ORBIVISOR_VM, ORBIVISOR_NODE and ORBIVISOR_THREADS (the Rust test sets them).",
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

/** 홈 노드 카드의 CPU 줄(할당 n / m vCPU와 그 뜻) */
async function homeCpu(page: Page) {
  await page.goto("/");
  return page
    .getByRole("group", { name: node, exact: true })
    .locator('[data-resource-line="cpu"] [data-facts]');
}

test("turns the overcommit limit on with a preview, blocks a start over it and sets a node ratio", async ({
  page,
}) => {
  await signIn(page);

  // 설정 › 자원(계획 110-9 짧은 장): 한도가 꺼져 있다(옛 동작) — 켜고 CPU ×1.0
  await page.goto("/settings/resources");
  const card = page.getByRole("region", { name: "Overcommit (allocation ratios)" });
  await expect(card.getByText("Off — no limit")).toBeVisible();
  await card.getByRole("switch", { name: "Allocation limit" }).click();
  await card.getByRole("button", { name: "Change CPU ratio" }).click();
  const cpu = card.getByRole("spinbutton", { name: "CPU ratio" });
  await cpu.fill("1");
  // 변경 내용 저장 구역의 미리 보기(쓰지 않음): 할당 가능 vCPU 한도 없음 → 스레드 × 1
  const bar = page.getByRole("region", { name: "Save changes" });
  await expect(
    bar.getByText(new RegExp(`Allocatable vCPUs no limit → ${threads}\\b`)),
  ).toBeVisible();
  await expect(bar).toContainText(/no node goes over/);
  await expect(bar).toContainText(`Stopped VMs that could no longer start`);
  await expect(bar).toContainText(vm);
  await bar.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Settings saved.")).toBeVisible();
  await expect(card.getByText("On", { exact: true })).toBeVisible();

  // 홈: 할당 0 / 스레드 vCPU · 물리 스레드 × 1
  const facts = await homeCpu(page);
  await expect(facts).toContainText(`Allocated0 / ${threads} vCPU${threads} physical × 1`);

  // 한도를 넘는 VM 켜기는 쉬운 말 오류(409 overcommit_cpu)로 막히고 VM은 꺼진 채
  await page.goto(`/vms/${vm}`);
  await expect(page.getByRole("heading", { name: vm, exact: true })).toBeVisible();
  const [answer] = await Promise.all([
    page.waitForResponse(
      (r) => r.request().method() === "POST" && /\/vms\/[^/]+\/actions\/start$/.test(r.url()),
    ),
    page.getByRole("button", { name: "Start", exact: true }).click(),
  ]);
  expect(answer.status()).toBe(409);
  expect(((await answer.json()) as { code: string }).code).toBe("overcommit_cpu");
  await expect(page.getByText(/Not enough allocatable vCPUs \(overcommit limit\)/)).toBeVisible();
  await expect(page.getByTestId("vm-phase")).toHaveText("Stopped");

  // 노드 상세 ⋯ "노드 배율": 이 노드만 CPU ×2.0(미리 보기 한 줄)
  await page.goto(`/nodes/${node}`);
  await page.getByRole("button", { name: `Actions for ${node}`, exact: true }).click();
  await page.getByRole("menuitem", { name: "Node ratios" }).click();
  const dialog = page.getByRole("dialog", { name: `Node ratios — ${node}` });
  await dialog.getByRole("spinbutton", { name: "CPU ratio" }).fill("2");
  await expect(
    dialog.getByText(new RegExp(`Allocatable on this node: vCPUs ${threads} → ${threads * 2}\\b`)),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText(`Saved the node ratios of ${node}.`)).toBeVisible();
  await expect(dialog).toBeHidden();

  // 홈: 분모가 이 노드 배율을 따른다
  const after = await homeCpu(page);
  await expect(after).toContainText(`Allocated0 / ${threads * 2} vCPU`);
  await expect(after).toContainText(`${threads} physical · this node ×2`);
});
