import { expect, type Page, test } from "@playwright/test";
import { openItem } from "./nav";

// 계획 71·77-5: VM 만들기 한 화면(용도 카드 → 가운데 VM 구성도)으로 VM을 셋 만든다 — 칸을 누르면 그 자리에 뜨는 고르기
// 창으로 고른다: 넓은 화면 마우스(b1, NIC를 더한 뒤 그 줄의 ⋮ "빼기"·폴더·vCPU/메모리 칩 포함), 키보드만(b2), 휴대폰 폭의
// 아래 서랍(b3). 모두 꺼진 채 만든다(QEMU를 켜지 않음). b1은 문제가 칸에 붙는지 본다: 이미 있는 볼륨 `b1-disk0`과 이름이
// 겹침(브라우저 오류 — 서버에 묻지 않음), 풀 여유보다 큰 디스크(서버 경고 — 디스크 줄), vCPU 할당량 1인 폴더 `/q`(서버 오류 —
// VM 본체, 만들기를 누르면 까닭). 1440×900에서 문서 높이가 화면을 넘지 않는다(스크롤 없음). 클러스터·풀·그 볼륨·폴더는 Rust
// 테스트(`crates/orbivisord/tests/web.rs`)가 준비하고 만든 VM을 확인한다.
const user = process.env.ORBIVISOR_USER ?? "admin";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
/** 새 디스크를 만들 dir 풀 이름 */
const pool = process.env.ORBIVISOR_POOL ?? "";
if (!password || !pool) {
  throw new Error("Set ORBIVISOR_PASSWORD and ORBIVISOR_POOL (the Rust test sets them).");
}

async function signIn(page: Page) {
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/);
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: /( cluster|^Dashboard)$/ })).toBeVisible();
}

/** 가상 머신 › 모든 VM의 "VM 만들기" → 용도 카드 "빈 VM"(늦게 읽는 조각) */
async function openCreate(page: Page) {
  await openItem(page, "Virtual machines");
  await page.getByRole("link", { name: "Create VM", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Create a virtual machine" })).toBeVisible();
  // 용도 없는 주소는 리눅스 서버로 바로 열린다 — 용도는 "Change"의 카드 창에서
  await expect(page.getByText("Use: Linux server")).toBeVisible();
  await page.getByRole("button", { name: "Change", exact: true }).click();
  await page.getByRole("button", { name: /^Blank VM/ }).click();
  await expect(page).toHaveURL(/\/vms\/-new\?purpose=blank$/);
}

const slot = (page: Page, name: string | RegExp) =>
  page.getByRole("group", { name: typeof name === "string" ? new RegExp(`^${esc(name)}`) : name });
const esc = (s: string) => s.replace(/[()]/g, "\\$&");
/** 디스크·CD·NIC 줄의 단추(누르면 그 줄의 고르기 창) */
const row = (page: Page, name: string) =>
  page.getByRole("button", { name: new RegExp(`^${esc(name)} `) });
/** 빌더의 알림 줄(화면 읽기용 `role=status`) */
const announcer = (page: Page) =>
  page.locator("div[role=status].sr-only").filter({ hasText: /\S/ });
/** 요약의 서버 확인 상태 줄(알림 줄에도 같은 글이 있다) */
const checkStatus = (page: Page, text: string) =>
  page.getByRole("complementary").getByText(text, { exact: true });
const create = (page: Page) => page.getByRole("button", { name: "Create", exact: true });

/** 더하기 타일(`Add a disk` 등)을 눌러 고르기 창을 열고 `option`을 고른다. 고르면 창이 닫힌다. */
async function add(page: Page, tile: string, option: RegExp) {
  await page.getByRole("button", { name: tile, exact: true }).click();
  const dialog = page.getByRole("dialog", { name: tile });
  await dialog.getByRole("option", { name: option }).click();
  await expect(dialog).toBeHidden();
}

/** 만든 VM의 상세 화면에 왔다. */
async function created(page: Page, name: string) {
  await expect(page).toHaveURL(new RegExp(`/vms/${name}$`), { timeout: 60_000 });
  await expect(page.getByRole("heading", { name, exact: true })).toBeVisible();
}

test.use({ locale: "en-US" });

test("builds a VM with the mouse from the pickers, with server problems on their slots", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await signIn(page);
  await openCreate(page);
  // 한 화면: 1440×900에서 문서가 화면보다 길지 않다.
  expect(
    await page.evaluate(() => document.documentElement.scrollHeight <= window.innerHeight),
  ).toBe(true);
  // 이름을 넣기 전에는 빨간 오류가 없다.
  await expect(page.getByLabel("Name", { exact: true })).not.toHaveAttribute("aria-invalid");
  await page.getByLabel("Name", { exact: true }).fill("b1");
  // NIC를 더하고, 그 줄의 ⋮ 메뉴에서 뺀다.
  await add(page, "Add a NIC", /^user/);
  await expect(row(page, "NIC 1 (user)")).toBeVisible();
  await page.getByRole("button", { name: "Actions for NIC 1 (user)" }).click();
  await page.getByRole("menuitem", { name: "Remove" }).click();
  await expect(row(page, "NIC 1 (user)")).toHaveCount(0);
  await expect(announcer(page)).toContainText("Moved NIC 1 (user) to Remove.");

  // 디스크(풀의 새 디스크)와 NIC를 고르기 창으로 더한다.
  await add(page, "Add a disk", new RegExp(`^New disk in ${pool}`));
  await expect(row(page, "Disk 1 (b1-disk0)")).toBeVisible();
  await expect(announcer(page)).toContainText(
    `Disks (top boots first): chose New disk in ${pool}. 1 disk.`,
  );
  await add(page, "Add a NIC", /^user/);
  await expect(row(page, "NIC 1 (user)")).toBeVisible();
  await page.getByRole("checkbox", { name: "Start after creating" }).uncheck();

  // 브라우저가 아는 문제: 볼륨 b1-disk0이 이미 있다 → 디스크 줄에 오류, 서버에는 아직 묻지 않음. 만들기를 누르면 까닭.
  const disk = slot(page, "Disk 1 (b1-disk0)");
  await expect(disk).toContainText("A volume with this name already exists.");
  await create(page).click();
  await expect(
    page.getByRole("button", { name: /^Cannot create yet: A volume with this name/ }),
  ).toBeVisible();
  await expect(
    checkStatus(page, "The server check runs when the browser finds no errors."),
  ).toBeVisible();

  // 디스크 줄을 눌러 그 줄의 고르기 창에서 볼륨 이름을 바꾸고 디스크를 풀 여유보다 크게(4 TiB) → 서버 확인의 경고가 그 줄에
  await row(page, "Disk 1 (b1-disk0)").click();
  const settings = page.getByRole("dialog", { name: /^Disk 1 / });
  await expect(settings.getByRole("listbox", { name: "Pool" })).toBeVisible();
  await settings.getByLabel("Volume name").fill("b1-root");
  await expect(page.getByRole("dialog", { name: "Disk 1 (b1-root)" })).toBeVisible();
  const size = settings.getByRole("textbox", { name: "Size (GiB)" });
  await size.fill("4096");
  const big = slot(page, "Disk 1 (b1-root)");
  await expect(big).toContainText(`storage pool "${pool}" has`, { timeout: 15_000 });
  await expect(big).toHaveAttribute("data-level", "warn");
  await size.fill("1");
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await expect(settings).toBeHidden();
  await expect(checkStatus(page, "Server check: passed.")).toBeVisible({ timeout: 15_000 });

  // 폴더 /q(할당량 vCPU 1)를 고르면 서버 확인이 할당량 오류를 VM 본체에 붙이고, 만들기를 누르면 그 까닭을 보인다.
  await page.getByLabel("Folder", { exact: true }).selectOption({ label: "/q" });
  const whole = slot(page, /^VM, \d problems?$/);
  await expect(whole).toContainText("folder /q would use 2 of 1 vCPUs", { timeout: 15_000 });
  await expect(whole).toHaveAttribute("data-level", "error");
  await expect(checkStatus(page, "Server check: 1 problem.")).toBeVisible();
  await create(page).click();
  await expect(
    page.getByRole("button", { name: "Cannot create yet: folder /q would use 2 of 1 vCPUs" }),
  ).toBeVisible();
  // vCPU 1·메모리 1 GiB 칩을 누르면 통과한다.
  await page.getByRole("button", { name: "vCPUs 1", exact: true }).click();
  await page.getByRole("button", { name: "Memory (GiB) 1 GiB", exact: true }).click();
  await expect(slot(page, /^CPU & memory/)).toContainText("1 vCPU · 1 GiB");
  await expect(checkStatus(page, "Server check: passed.")).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText(/Motherboard (virt|q35)/)).toBeVisible();

  // 보낼 요청 그대로: JSON(볼륨 먼저)과 CLI
  await page.getByRole("button", { name: "View requests (JSON, CLI)" }).click();
  await page.getByRole("tab", { name: "JSON" }).click();
  const panel = page.getByRole("tabpanel");
  await expect(panel).toContainText("# POST /api/v1/volumes");
  await expect(panel).toContainText("# POST /api/v1/vms");
  await expect(panel).toContainText('"name": "b1-root"');
  await page.getByRole("tab", { name: "CLI" }).click();
  await expect(panel).toContainText(`orbivisorctl volume create b1-root --pool ${pool} --size 1G`);
  await expect(panel).toContainText("orbivisorctl vm create b1");
  await page.keyboard.press("Escape");

  await create(page).click();
  await created(page, "b1");
});

test("builds a VM with the keyboard only", async ({ page }) => {
  await signIn(page);
  // 주소로 바로 열면 그 용도의 그림이다.
  await page.goto("/vms/-new?purpose=blank");
  await expect(page.getByRole("heading", { name: "Create a virtual machine" })).toBeVisible();
  await expect(slot(page, "NICs")).toContainText("Connect the VM to a network");
  await page.getByLabel("Name", { exact: true }).fill("b2");

  // 메모리 칩 4 GiB(키보드로)
  const four = page.getByRole("button", { name: "Memory (GiB) 4 GiB", exact: true });
  await four.focus();
  await page.keyboard.press("Space");
  await expect(slot(page, /^CPU & memory/)).toContainText("2 vCPU · 4 GiB");

  // 더하기 타일에서 Enter → 창의 첫 고를 수 있는 항목(풀의 새 디스크)에 초점 → Enter로 고름
  const addDisk = page.getByRole("button", { name: "Add a disk", exact: true });
  await addDisk.focus();
  await page.keyboard.press("Enter");
  const disks = page.getByRole("dialog", { name: "Add a disk" });
  await expect(
    disks.getByRole("option", { name: new RegExp(`^New disk in ${pool}`) }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(disks).toBeHidden();
  await expect(row(page, "Disk 1 (b2-disk0)")).toBeVisible();
  await expect(announcer(page)).toContainText("1 disk.");

  // 열고 Esc: 고르지 않고 닫히며 초점은 더하기 타일로
  const addNic = page.getByRole("button", { name: "Add a NIC", exact: true });
  await addNic.focus();
  await page.keyboard.press("Enter");
  const nics = page.getByRole("dialog", { name: "Add a NIC" });
  await expect(nics).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(nics).toBeHidden();
  await expect(addNic).toBeFocused();
  await expect(row(page, "NIC 1 (user)")).toHaveCount(0);

  // 다시 열고 ↓·↑로 user까지 옮겨 Enter
  await page.keyboard.press("Enter");
  const userNet = nics.getByRole("option", { name: /^user/ });
  await expect(nics.getByRole("option").first()).toBeFocused();
  for (
    let i = 0;
    i < 20 && !(await userNet.evaluate((el) => el === document.activeElement));
    i += 1
  ) {
    await page.keyboard.press("ArrowDown");
  }
  await expect(userNet).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(nics).toBeHidden();
  await expect(row(page, "NIC 1 (user)")).toBeVisible();
  await expect(announcer(page)).toContainText("1 NIC.");

  const start = page.getByRole("checkbox", { name: "Start after creating" });
  await start.focus();
  await page.keyboard.press("Space");
  await expect(start).not.toBeChecked();
  await expect(checkStatus(page, "Server check: passed.")).toBeVisible({
    timeout: 15_000,
  });
  await create(page).focus();
  await page.keyboard.press("Enter");
  await created(page, "b2");
});

test("builds a VM at phone width from the bottom-sheet pickers", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  // 휴대폰 폭의 사이드바는 메뉴 단추 뒤에 있다 — 만들기 주소로 바로 가서 용도 창의 카드를 누른다.
  await page.goto("/vms/-new");
  await page.getByRole("button", { name: "Change", exact: true }).click();
  await page.getByRole("button", { name: /^Blank VM/ }).click();
  await page.getByLabel("Name", { exact: true }).fill("b3");
  await page.getByRole("button", { name: "Memory (GiB) 4 GiB", exact: true }).click();

  // 더하기 타일을 누르면 고르기 창이 아래 서랍으로 열리고, 고르면 닫힌다.
  await page.getByRole("button", { name: "Add a disk", exact: true }).click();
  const sheet = page.getByRole("dialog", { name: "Add a disk" });
  await expect(sheet).toHaveClass(/vb-sheet/);
  await page.keyboard.press("Escape");
  await expect(sheet).toBeHidden();
  await add(page, "Add a disk", new RegExp(`^New disk in ${pool}`));
  await expect(row(page, "Disk 1 (b3-disk0)")).toBeVisible();
  await add(page, "Add a NIC", /^user/);
  await expect(row(page, "NIC 1 (user)")).toBeVisible();

  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
    ),
  ).toBe(true);
  await page.getByRole("checkbox", { name: "Start after creating" }).uncheck();
  await expect(checkStatus(page, "Server check: passed.")).toBeVisible({
    timeout: 15_000,
  });
  await create(page).click();
  await created(page, "b3");
});

// 계획 72·80-7: 이전·가져오기(합친 목록·원본 연결·새 이전 마법사)와 내보내기 보기가 휴대폰 폭에서 가로로 넘치지 않는다(어둠
// 테마도). 원본이 없는 클러스터라 빈 보기다 — 원본·마법사의 흐름은 `vmware.spec.ts`가 본다.
test("opens the migration and export views at phone width", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  for (const [path, heading] of [
    ["/migrations", "Migrate & import"],
    ["/migrations/sources", "Source connections"],
    ["/vm-exports", "Exports"],
    ["/migrations/-new", "New migration"],
  ] as const) {
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.goto(path);
      await expect(page.getByRole("heading", { level: 1, name: heading })).toBeVisible();
      expect(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
        ),
        `${path} (${colorScheme}) scrolls sideways`,
      ).toBe(true);
    }
  }
  await page.emulateMedia({ colorScheme: null });
});

// 계획 73: 감사 탭의 변경 기록·코드로 관리(YAML) 보기와 보안 탭의 인증서 보기가 휴대폰 폭에서 가로로 넘치지 않는다(어둠 테마도).
// 이 파일의 앞 시험이 만든 VM이 변경 기록에 줄로 남는다(만들기 — 웹 출처). 되돌리기 흐름은 스테이지 7의 `history.spec.ts`가 본다.
test("opens the change history, managed-as-code and certificates views at phone width", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  for (const [path, heading] of [
    ["/history", "Change history"],
    ["/apply-sets", "Managed as code (YAML)"],
    ["/settings/certificates", "Certificates"],
  ] as const) {
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.goto(path);
      await expect(page.getByRole("heading", { level: 1, name: heading })).toBeVisible();
      expect(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
        ),
        `${path} (${colorScheme}) scrolls sideways`,
      ).toBe(true);
    }
  }
  // 변경 기록에 앞 시험이 만든 VM의 "만듦" 줄이 있고, 대상을 누르면 서랍이 열린다(휴대폰 폭에서도 넘치지 않음).
  // 계획 85-3부터 줄은 DataTable 카드다 — 대상(종류 + 이름)이 단추이고 "만듦" 칩은 같은 카드의 둘째 줄에 있다.
  await page.emulateMedia({ colorScheme: null });
  await page.goto("/history?kind=vm");
  const row = page
    .getByRole("listitem")
    .filter({ hasText: "Created" })
    .getByRole("button", { name: "VM b1", exact: true });
  await expect(row).toBeVisible();
  await row.click();
  await expect(page.getByRole("dialog", { name: "VM b1" })).toBeVisible();
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
    ),
  ).toBe(true);
});

// 홈을 좁힐 때 글이 한 줄로 밀려 옆 칸·카드 밖으로 넘치던 것(사용자 신고 — 표 칸 바탕의 `whitespace-nowrap`). 위젯을 모두 켜고
// 노드 표·VM 노드별 보기로 네 폭 사이의 폭에서도 본다: 문서 가로 넘침 0, 표 칸·카드 밖으로 삐져나온 글 0.
test("keeps the home dashboard text inside its boxes while the window narrows", async ({
  page,
}) => {
  await signIn(page);
  await page.evaluate(async () => {
    const who = (await (await fetch("/api/v1/auth/whoami")).json()) as { user: string };
    // 위젯 모두(`dashboard/layout.ts` WIDGETS)
    const order = [
      "health",
      "resources",
      "nodes",
      "vmUsage",
      "alerts",
      "tasks",
      "pools",
      "clusterCharts",
      "favorites",
      "capacity",
    ];
    localStorage.setItem(
      `opl.${who.user}.home.layout`,
      JSON.stringify({ order, hidden: [], v: 4 }),
    );
    localStorage.setItem(`opl.${who.user}.home.nodesView`, "table");
    localStorage.setItem(`opl.${who.user}.home.vmUsageView`, "nodes");
  });
  await page.goto("/");
  await expect(page.getByRole("heading", { name: /( cluster|^Dashboard)$/ })).toBeVisible();
  for (const width of [1920, 1440, 1180, 1024, 900, 760, 600, 480, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.waitForTimeout(400);
    const bad = await page.evaluate(() => {
      const out: string[] = [];
      const d = document.documentElement;
      if (d.scrollWidth > d.clientWidth)
        out.push(`page scrolls sideways by ${d.scrollWidth - d.clientWidth}`);
      const main = document.querySelector("main")!;
      for (const box of main.querySelectorAll("td, [data-slot=card]")) {
        const r = box.getBoundingClientRect();
        if (!r.width) continue;
        for (const el of box.querySelectorAll<HTMLElement>("*")) {
          if (el.closest("svg, .sr-only")) continue;
          const q = el.getBoundingClientRect();
          if (q.width && (q.right > r.right + 1 || q.left < r.left - 1)) {
            out.push(
              `"${el.textContent?.trim().slice(0, 40)}" leaves its ${box.tagName.toLowerCase()}`,
            );
            break;
          }
        }
      }
      return out;
    });
    expect(bad, `home at ${width}px`).toEqual([]);
  }
});
