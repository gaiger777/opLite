import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { List } from "@/api/live";
import type { Node, Task, Volume } from "@/api/types";
import i18n from "@/i18n";
import { ROLE_LABEL } from "@/images/library";
import { expectNoAxeViolations } from "@/test/axe";
import { CEPH, LOADS, LOCAL, network, NODE_A, NODE_ARM, NODE_B, TEMPLATE } from "@/test/builder";
import {
  folder,
  haGroup,
  isoVolume,
  pool,
  poolState,
  securityGroup,
  task,
  vm,
  volume,
} from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { BuilderPage } from "@/vmBuilder/BuilderPage";
import builderEn from "@/vmBuilder/i18n/en.json";
import builderKo from "@/vmBuilder/i18n/ko.json";
import { CHECK_DELAY_MS } from "@/vmBuilder/useServerCheck";

/** 빌더의 세상: 영역 a·b의 두 노드, 공유 풀 ceph·로컬 풀, 네트워크 lan·SDN tenant, 보안 그룹, ISO, 템플릿 */
function world({
  features = false,
  nodes = [NODE_A, NODE_B],
}: { features?: boolean; nodes?: Node[] } = {}) {
  mockLists({
    node: nodes.map((n) =>
      features ? { ...n, status: { ...n.status, features: ["vm-check"] } } : n,
    ),
    "storage-pool": [CEPH, LOCAL],
    volume: [
      volume("spare", "ceph"),
      volume("tmpl-disk0", "ceph", { attached_to: TEMPLATE.id }),
      isoVolume("alpine", "ceph"),
    ],
    network: [network("lan"), network("tenant", true)],
    "security-group": [securityGroup("web"), securityGroup("ssh")],
    "ha-group": [haGroup("pair", 1)],
    vm: [TEMPLATE],
  });
  server.use(
    http.get(apiUrl("/placement"), () => HttpResponse.json({ leader: "x", nodes: LOADS })),
  );
}

/** 만들기 화면을 용도 `purpose`(빈 글이면 용도 카드부터)로 연다. `query`는 주소에 더할 것 */
function open(purpose = "blank", query = "") {
  const search = [purpose && `purpose=${purpose}`, query].filter(Boolean).join("&");
  return renderPage(<BuilderPage />, {
    path: "/vms/-new",
    url: `/vms/-new${search ? `?${search}` : ""}`,
  });
}

/** 용도 카드 창을 연다 — 용도 없는 주소는 리눅스 서버로 바로 열리므로 제목 옆 "바꾸기"로 */
async function cards(change = "Change") {
  await userEvent.click(await screen.findByRole("button", { name: change }));
  return screen.findByRole("dialog");
}

const slot = (name: string | RegExp) => screen.getByRole("group", { name });
/** 줄(디스크·CD·NIC)의 고르기 창 단추(이름이 칸 이름으로 시작 — 빼기 단추는 "Remove …") */
const block = (name: string) =>
  screen.getByRole("button", { name: new RegExp(`^${name.replace(/[()]/g, "\\$&")} `) });
const status = () => document.querySelector("[role=status]")!;
/** 부팅 순서 칸의 장치 이름(부팅 차례대로) */
const bootOrder = () =>
  within(screen.getByRole("list", { name: "Boot order" }))
    .getAllByRole("listitem")
    .map((li) => li.querySelector(".font-medium")?.textContent);
const create = () => screen.getByRole("button", { name: "Create" });
/** 그 칸의 고치기(연필) 단추 */
const edit = (name: string) => screen.getByRole("button", { name: `Edit ${name}` });

/** 단추를 눌러 고르기 창을 연다(창 이름은 `title`). */
async function openPicker(
  user: ReturnType<typeof userEvent.setup>,
  button: HTMLElement,
  title: string | RegExp,
) {
  await user.click(button);
  return screen.findByRole("dialog", { name: title });
}
/** 창의 항목 하나(이름이 `name`으로 시작) */
const option = (dialog: HTMLElement, name: string | RegExp) =>
  within(dialog).getByRole("option", {
    name: typeof name === "string" ? new RegExp(`^${name.replace(/[()]/g, "\\$&")}`) : name,
  });
/** 창을 열어 항목을 고른다(고르면 창이 닫힘). */
async function choose(
  user: ReturnType<typeof userEvent.setup>,
  button: HTMLElement,
  title: string | RegExp,
  name: string | RegExp,
) {
  const dialog = await openPicker(user, button, title);
  await user.click(option(dialog, name));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: title })).toBeNull());
}
const placement = () => screen.getByRole("button", { name: /^Placement: / });

/** 이름을 짓는다 — 용도 "리눅스 서버"(`open("linux")`: 보통 + Linux + ceph 새 디스크 + lan NIC)와 함께 쓴다. */
async function quickVm(user: ReturnType<typeof userEvent.setup>, name = "web") {
  // 리눅스 카드는 OS 고르기 창을 연다 — 닫고 이름을 짓는다.
  if (screen.queryByRole("dialog", { name: "Pick the OS" })) {
    await user.keyboard("{Escape}");
  }
  await user.type(await screen.findByLabelText("Name"), name);
  await screen.findByRole("button", { name: /^Disk 1 / });
}

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
});

it("opens as a Linux server, offers the use cards under Change, then shows the whole VM in the center with no parts box, without axe violations", async () => {
  world();
  const first = open("");
  expect(
    await screen.findByRole("heading", { name: "Create a virtual machine" }),
  ).toBeInTheDocument();
  // 용도 없는 주소는 카드 화면 없이 리눅스 서버로 바로 열고 주소에 적는다(OS 고르기 창은 저절로 열지 않음).
  expect(await screen.findByText("Use: Linux server")).toBeInTheDocument();
  expect(first.router.state.location.search).toBe("?purpose=linux");
  expect(screen.queryByRole("dialog")).toBeNull();
  await cards();
  expect(screen.getByRole("heading", { name: "What will this VM run?" })).toBeInTheDocument();
  // 카드마다 기본 크기, 템플릿 카드는 안에서 템플릿을 고른다.
  expect(screen.getByRole("button", { name: /^Database/ })).toHaveTextContent(
    "4 vCPU · 16 GiB · disk 32 GiB + 100 GiB",
  );
  await expectNoAxeViolations(first.container, { disable: ["region"] });
  await userEvent.click(screen.getByRole("button", { name: /^From a template/ }));
  expect(screen.getByRole("button", { name: /^tmpl/ })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: /^Blank VM/ }));
  expect(first.router.state.location.search).toBe("?purpose=blank");
  // 부품 상자는 없다: 모든 칸이 가운데에 있고 빈 칸은 분명히 비었다고 보인다.
  expect(screen.queryByRole("heading", { name: "Parts" })).toBeNull();
  expect(screen.queryByRole("searchbox")).toBeNull();
  for (const name of [
    /^CPU & memory/,
    /^Disks(,|$)/,
    "CD drives",
    "NICs",
    /^Placement/,
    /^First-boot setup/,
    /^Protection/,
  ]) {
    expect(slot(name)).toBeInTheDocument();
  }
  expect(screen.getByRole("button", { name: "Add a disk" })).toHaveTextContent(
    "A new disk in a pool, or an existing volume",
  );
  expect(screen.getByRole("button", { name: "Add a CD drive" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Add a NIC" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^First-boot setup: Off/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^Protection: Off/ })).toBeInTheDocument();
  expect(placement()).toHaveAccessibleName(/^Placement: Automatic/);
  expect(
    screen.getByRole("button", { name: /^Firmware and security: (BIOS|UEFI)/ }),
  ).toHaveAttribute("aria-haspopup", "dialog");
  // 검사 경고는 그 칸(디스크)에 붙는다.
  expect(
    within(slot(/^Disks, 1 problem/)).getByText("The VM has no disk or CD drive to boot from."),
  ).toBeInTheDocument();
  // 이름을 넣기 전에는 빨간 오류가 없다.
  expect(screen.queryByText(/^Error/)).toBeNull();
  expect(screen.getByLabelText("Name")).not.toHaveAttribute("aria-invalid");
  // 움직임(고른 칸 반짝임)은 동작 줄이기를 고르지 않았을 때만 있다.
  const style = first.container.querySelector("style")!.textContent!;
  const motion = /@media\(prefers-reduced-motion:no-preference\)\{.*?\}\}\}/s;
  expect(style).toMatch(motion);
  expect(style.replace(motion, "")).not.toMatch(/@keyframes|animation/);
  await expectNoAxeViolations(first.container, { disable: ["region"] });
});

it("fills the picture from a use card and goes back to the cards", async () => {
  world();
  const { router } = open("");
  await cards();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: /^Windows 11 or Server/ }));
  await user.keyboard("{Escape}");
  // Windows: TPM·UEFI·SATA·e1000e, 4 vCPU·8 GiB, 64 GiB 디스크, lan NIC
  expect(block("Disk 1 (—)")).toHaveTextContent("64 GiB · ceph · sata");
  expect(block("NIC 1 (lan)")).toHaveTextContent("e1000e");
  expect(screen.getByRole("button", { name: "vCPUs 4" })).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("button", { name: "Memory (GiB) 8 GiB" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  expect(screen.getByText(/TPM/)).toBeInTheDocument();
  // 칩으로 바꾸고 되돌린다.
  await user.click(screen.getByRole("button", { name: "Memory (GiB) 16 GiB" }));
  expect(within(slot(/^CPU & memory/)).getByText("4 vCPU · 16 GiB · CPU host")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Undo" }));
  expect(within(slot(/^CPU & memory/)).getByText("4 vCPU · 8 GiB · CPU host")).toBeInTheDocument();
  await cards();
  expect(router.state.location.search).toBe("?purpose=windows");
  expect(
    await screen.findByRole("heading", { name: "What will this VM run?" }),
  ).toBeInTheDocument();
  // ISO 설치: 빈 CD 드라이브가 먼저 부팅하고, 그 드라이브를 눌러 ISO를 고른다.
  await user.click(screen.getByRole("button", { name: /^Install from ISO/ }));
  expect(block("CD drive 1 (—)")).toHaveTextContent("empty");
  expect(bootOrder()).toEqual(["CD 1", "Disk 1"]);
  await choose(user, block("CD drive 1 (—)"), "CD drive 1 (—)", "alpine");
  expect(block("CD drive 1 (alpine)")).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: /^CD drive \d/ })).toHaveLength(1);
  // 고른 줄이 잠깐 밝아지고 알린다.
  expect(block("CD drive 1 (alpine)").closest("[data-vb]")).toHaveAttribute("data-flash");
  expect(status()).toHaveTextContent("CD drive 1 (—): chose alpine.");
  // 둘째 CD를 먼저 부팅으로 켜면 첫째는 저절로 꺼진다(먼저 부팅하는 CD는 하나뿐)
  await choose(
    user,
    screen.getByRole("button", { name: "Add a CD drive" }),
    "Add a CD drive",
    "alpine",
  );
  await user.click(block("CD drive 2 (alpine)"));
  await user.click(await screen.findByRole("checkbox", { name: "Boot from this CD first" }));
  expect(bootOrder()).toEqual(["CD 2", "CD 1", "Disk 1"]);
  expect(screen.queryByText(/Boot orders must be/)).not.toBeInTheDocument();
});

it("opens each panel's picker where it was pressed and applies the choice", async () => {
  world();
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  // 디스크: 풀의 새 디스크와 있는 볼륨을 묶어 보인다.
  let dialog = await openPicker(
    user,
    screen.getByRole("button", { name: "Add a disk" }),
    "Add a disk",
  );
  expect(
    within(dialog).getByRole("group", { name: "New disk (20 GiB) in a pool" }),
  ).toBeInTheDocument();
  expect(within(dialog).getByRole("group", { name: "Existing volumes" })).toBeInTheDocument();
  await user.click(option(dialog, "New disk in ceph"));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(block("Disk 1 (web-disk0)")).toHaveTextContent("20 GiB · ceph · virtio-blk");
  expect(status()).toHaveTextContent("Disks: chose New disk in ceph. 1 disk.");
  expect(block("Disk 1 (web-disk0)").closest("[data-vb]")).toHaveAttribute("data-flash");
  // 디스크 줄: 풀을 바꾸고(지금 풀은 ✓) 세부 칸이 있다.
  dialog = await openPicker(user, block("Disk 1 (web-disk0)"), "Disk 1 (web-disk0)");
  expect(within(dialog).getByRole("listbox", { name: "Pool" })).toBeInTheDocument();
  expect(option(dialog, "ceph")).toHaveAttribute("aria-selected", "true");
  expect(within(dialog).getByLabelText("Bus")).toHaveValue("virtio-blk");
  await user.click(option(dialog, "local"));
  expect(block("Disk 1 (web-disk0)")).toHaveTextContent("20 GiB · local");
  // CD: 빈 드라이브나 ISO
  await choose(
    user,
    screen.getByRole("button", { name: "Add a CD drive" }),
    "Add a CD drive",
    "alpine",
  );
  expect(block("CD drive 1 (alpine)")).toBeInTheDocument();
  // NIC: 네트워크, 그 줄에서 보안 그룹
  await choose(user, screen.getByRole("button", { name: "Add a NIC" }), "Add a NIC", "lan");
  expect(block("NIC 1 (lan)")).toBeInTheDocument();
  await choose(user, block("NIC 1 (lan)"), "NIC 1 (lan)", /^web/);
  expect(within(slot("NICs")).getByText("web")).toBeInTheDocument();
  // 다시 고르면 뺀다.
  await choose(user, block("NIC 1 (lan)"), "NIC 1 (lan)", /^web/);
  expect(within(slot("NICs")).queryByText("web")).toBeNull();
  // 배치: 영역
  await choose(user, placement(), "Placement", "Zone b");
  expect(placement()).toHaveAccessibleName(/^Placement: Zone b · Only nodes in the zone/);
  // 보호: HA, 그리고 끄기
  await choose(
    user,
    screen.getByRole("button", { name: /^Protection: / }),
    "Protection",
    "High availability",
  );
  expect(
    screen.getByRole("button", { name: /^Protection: High availability/ }),
  ).toBeInTheDocument();
  await choose(
    user,
    screen.getByRole("button", { name: /^Protection: / }),
    "Protection",
    "No protection",
  );
  expect(screen.getByRole("button", { name: /^Protection: Off/ })).toBeInTheDocument();
  // 계산: 크기 프리셋
  await choose(user, edit("CPU & memory"), "CPU & memory", "Large");
  expect(within(slot(/^CPU & memory/)).getByText("4 vCPU · 8 GiB · CPU host")).toBeInTheDocument();
});

it("works the pickers with the keyboard: Enter opens, arrows move, Enter chooses, Escape gives focus back", async () => {
  world();
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  const add = screen.getByRole("button", { name: "Add a disk" });
  add.focus();
  await user.keyboard("{Enter}");
  const dialog = await screen.findByRole("dialog", { name: "Add a disk" });
  // 처음 초점은 첫 고를 수 있는 항목(로컬 풀 local은 고른 노드가 없어 고를 수 있음)
  const first = option(dialog, "New disk in ceph");
  await waitFor(() => expect(first).toHaveFocus());
  await user.keyboard("{ArrowDown}");
  expect(option(dialog, "New disk in local")).toHaveFocus();
  await user.keyboard("{End}");
  expect(option(dialog, "spare")).toHaveFocus();
  await user.keyboard("{Home}");
  expect(first).toHaveFocus();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(add).toHaveFocus());
  expect(screen.queryByRole("button", { name: /^Disk 1 / })).toBeNull();
  // 다시 열고 End → Enter: 있는 볼륨 spare를 붙인다.
  await user.keyboard("{Enter}");
  await screen.findByRole("dialog", { name: "Add a disk" });
  await user.keyboard("{End}{Enter}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(block("Disk 1 (spare)")).toBeInTheDocument();
});

it("searches a long list, chooses the first match with Enter and skips blocked choices", async () => {
  world();
  mockLists({
    node: [NODE_A, NODE_B],
    "storage-pool": [CEPH, LOCAL],
    volume: ["a1", "a2", "b1", "b2", "c1", "c2", "c3"].map((n) => isoVolume(n, "ceph")),
    network: [network("lan")],
    vm: [TEMPLATE],
  });
  open();
  const user = userEvent.setup();
  await screen.findByLabelText("Name");
  const dialog = await openPicker(
    user,
    screen.getByRole("button", { name: "Add a CD drive" }),
    "Add a CD drive",
  );
  const search = within(dialog).getByRole("searchbox", { name: "Search ISO files" });
  await waitFor(() => expect(search).toHaveFocus());
  await user.type(search, "b");
  expect(
    within(dialog)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual([expect.stringMatching(/^b1/), expect.stringMatching(/^b2/)]);
  await user.keyboard("{ArrowDown}");
  expect(option(dialog, "b1")).toHaveFocus();
  await user.keyboard("{ArrowUp}");
  expect(search).toHaveFocus();
  await user.type(search, "zz");
  expect(within(dialog).getByText("Nothing matches.")).toBeInTheDocument();
  await user.clear(search);
  await user.type(search, "c2{Enter}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(block("CD drive 1 (c2)")).toBeInTheDocument();
});

it("shows why a choice cannot be made and does not apply it", async () => {
  world();
  open();
  const user = userEvent.setup();
  await screen.findByLabelText("Name");
  await choose(user, screen.getByRole("button", { name: "Add a NIC" }), "Add a NIC", "user");
  // NAT(user) NIC에는 보안 그룹을 걸 수 없다: 흐리게 까닭과 함께, 눌러도 놓지 않는다.
  const dialog = await openPicker(user, block("NIC 1 (user)"), "NIC 1 (user)");
  const web = option(dialog, /^web/);
  expect(web).toHaveAttribute("aria-disabled", "true");
  expect(web).toHaveTextContent("The user network (NAT) takes no security groups.");
  await user.click(web);
  expect(screen.getByRole("dialog", { name: "NIC 1 (user)" })).toBeInTheDocument();
  expect(within(slot("NICs")).queryByText("web")).toBeNull();
});

/** 디스크 둘(새 디스크 web-disk0, 있는 볼륨 spare)을 고르기 창으로 더한다. 블록 이름을 차례로 돌려주는 함수를 준다. */
async function twoDisks(user: ReturnType<typeof userEvent.setup>) {
  await user.type(await screen.findByLabelText("Name"), "web");
  await choose(
    user,
    screen.getByRole("button", { name: "Add a disk" }),
    "Add a disk",
    "New disk in ceph",
  );
  await choose(user, screen.getByRole("button", { name: "Add a disk" }), "Add a disk", "spare");
  const names = () =>
    within(slot(/^Disks(,|$)/))
      .getAllByRole("button", { name: /^Disk \d/ })
      .map((b) => /^Disk \d \([^)]*\)/.exec(b.getAttribute("aria-label") ?? "")?.[0]);
  expect(names()).toEqual(["Disk 1 (web-disk0)", "Disk 2 (spare)"]);
  return names;
}

it("reorders (boot order) with the grip's arrow keys, removes disks from their menu, and undoes", async () => {
  world();
  open();
  const user = userEvent.setup();
  const names = await twoDisks(user);
  expect(screen.queryByRole("menuitem", { name: "Move up" })).not.toBeInTheDocument();
  screen.getByRole("button", { name: "Reorder Disk 2 (spare) — drag, or use ↑/↓" }).focus();
  await user.keyboard("{ArrowUp}");
  expect(names()).toEqual(["Disk 1 (spare)", "Disk 2 (web-disk1)"]);
  await user.click(screen.getByRole("button", { name: "Remove Disk 1 (spare)" }));
  expect(names()).toEqual(["Disk 1 (web-disk0)"]);
  await user.click(screen.getByRole("button", { name: "Undo" }));
  expect(names()).toEqual(["Disk 1 (spare)", "Disk 2 (web-disk1)"]);
  // ⌘Z·Ctrl+Z(입력 칸 밖)
  fireEvent.keyDown(document.body, { key: "z", ctrlKey: true });
  expect(names()).toEqual(["Disk 1 (web-disk0)", "Disk 2 (spare)"]);
});

it("drags a disk by its grip to another place in the boot order", async () => {
  world();
  open();
  const user = userEvent.setup();
  const names = await twoDisks(user);
  // jsdom은 자리를 재지 않는다 — 줄마다 40px 높이로 둔다(1번 0~40, 2번 40~80).
  const rows = screen
    .getAllByRole("group")
    .filter((g) => /^Disk \d/.test(g.getAttribute("aria-label") ?? ""));
  rows.forEach((r, i) => {
    r.getBoundingClientRect = () =>
      ({
        top: i * 40,
        height: 40,
        bottom: i * 40 + 40,
        left: 0,
        right: 100,
        width: 100,
      }) as DOMRect;
  });
  const grip = screen.getByRole("button", {
    name: "Reorder Disk 1 (web-disk0) — drag, or use ↑/↓",
  });
  fireEvent.pointerDown(grip, { button: 0, clientY: 20, pointerId: 1 });
  fireEvent.pointerMove(grip, { clientY: 70, pointerId: 1 });
  expect(rows[0]).toHaveAttribute("data-dragging");
  expect(rows[1]).toHaveAttribute("data-drop", "after");
  fireEvent.pointerUp(grip, { clientY: 70, pointerId: 1 });
  expect(names()).toEqual(["Disk 1 (spare)", "Disk 2 (web-disk1)"]);
  // Esc는 끌기를 그만둔다
  const again = screen.getByRole("button", { name: "Reorder Disk 1 (spare) — drag, or use ↑/↓" });
  fireEvent.pointerDown(again, { button: 0, clientY: 20, pointerId: 2 });
  fireEvent.keyDown(window, { key: "Escape" });
  fireEvent.pointerUp(again, { clientY: 70, pointerId: 2 });
  expect(names()).toEqual(["Disk 1 (spare)", "Disk 2 (web-disk1)"]);
});

it("sets the boot order of disks and CDs in one numbered list", async () => {
  world();
  open();
  const user = userEvent.setup();
  await twoDisks(user);
  // 값을 정하지 않은 디스크는 차례로 부팅한다(번호 배지도 그 차례).
  expect(bootOrder()).toEqual(["Disk 1", "Disk 2"]);
  await user.click(screen.getByRole("button", { name: "Boot Disk 2 earlier" }));
  expect(bootOrder()).toEqual(["Disk 2", "Disk 1"]);
  expect(status()).toHaveTextContent("Moved Disk 2 to boot position 1.");
  // 목록 칸의 줄 순서는 그대로다(부팅 순서만 바뀜).
  expect(block("Disk 1 (web-disk0)")).toBeInTheDocument();
  // 디스크를 빼면 "부팅 안 함"으로 내려가고 그 디스크 줄에도 보인다. 다시 넣으면 맨 뒤.
  await user.click(screen.getByRole("button", { name: "Do not boot from Disk 1" }));
  expect(bootOrder()).toEqual(["Disk 2"]);
  expect(block("Disk 1 (web-disk0)")).toHaveTextContent("Does not boot");
  // 마지막 부팅 디스크는 뺄 수 없다.
  expect(screen.queryByRole("button", { name: "Do not boot from Disk 2" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Boot from it" }));
  expect(bootOrder()).toEqual(["Disk 2", "Disk 1"]);
  // 되돌리기
  await user.click(screen.getByRole("button", { name: "Undo" }));
  expect(bootOrder()).toEqual(["Disk 2"]);
});

it("edits the chosen block in the inspector: sliders, numbers and the form's cloud-init", async () => {
  world();
  open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  await user.click(edit("CPU & memory"));
  const memory = screen.getByLabelText("Memory (MiB)", { selector: "input:not([type=range])" });
  await user.clear(memory);
  await user.type(memory, "8192");
  expect(within(slot("CPU & memory")).getByText("2 vCPU · 8 GiB · CPU host")).toBeInTheDocument();
  // 메모리 밀대는 256 MiB 단위·로그 눈금
  fireEvent.change(screen.getByRole("slider", { name: "Memory (MiB)" }), {
    target: { value: "11" },
  });
  expect(memory).toHaveValue("2048");
  await user.click(screen.getByRole("button", { name: "Close" }));

  // 첫 부팅: 조각을 고르면 켜지고 창은 열린 채 폼의 cloud-init 칸이 보인다.
  const ci = await openPicker(
    user,
    screen.getByRole("button", { name: /^First-boot setup: / }),
    "First-boot setup",
  );
  await user.click(option(ci, "User and SSH keys"));
  expect(screen.getByRole("dialog", { name: "First-boot setup" })).toBeInTheDocument();
  await user.type(within(ci).getByLabelText("User"), "ops");
  expect(within(slot("First-boot setup")).getByText("ops")).toBeInTheDocument();
});

// 계획 129: cloud-init을 켜면 게스트 에이전트 자동 설치가 켜지고, 사용자가 끄면 그대로다.
it("turns guest agent install on with first-boot setup when the cluster has guest tools", async () => {
  const tools = (n: Node): Node => ({
    ...n,
    status: {
      ...n.status,
      features: ["guest-tools"],
      guest_tools: { version: "1.0.0", sha256: "a".repeat(64) },
    },
  });
  world({ nodes: [tools(NODE_A), tools(NODE_B)] });
  open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  const ci = await openPicker(
    user,
    screen.getByRole("button", { name: /^First-boot setup: / }),
    "First-boot setup",
  );
  await user.click(option(ci, "User and SSH keys"));
  await user.type(within(ci).getByLabelText("User"), "ops");
  await user.keyboard("{Escape}");
  // 화면이 고른 기본값은 "고급 설정에서 고친 칸"이 아니다
  expect(screen.queryByText(/Changed in advanced settings/)).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Advanced settings" }));
  const drawer = await screen.findByRole("dialog", { name: "Advanced settings" });
  const install = within(drawer).getByRole("switch", { name: "Install the guest agent" });
  expect(install).toBeChecked();
  expect(within(drawer).getByRole("switch", { name: "QEMU guest agent" })).toBeChecked();
  expect(
    within(drawer).getByText(
      /Installs the distribution's qemu-guest-agent, or the Orbivisor agent/,
    ),
  ).toBeInTheDocument();
  await user.selectOptions(within(drawer).getByLabelText("Agent"), "orbivisor");
  expect(within(drawer).getByText(/onlining of hot-added vCPUs and memory/)).toBeInTheDocument();
  await user.click(install);
  expect(install).not.toBeChecked();
  await user.keyboard("{Escape}");
  expect(
    screen.getByText(/Changed in advanced settings: 1 field \(agent kind\)/),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "View requests (JSON, CLI)" }));
  expect(screen.getByRole("tabpanel")).not.toHaveTextContent('"install": true');
});

it("leaves guest agent install off when a node does not know guest tools", async () => {
  world();
  open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  const ci = await openPicker(
    user,
    screen.getByRole("button", { name: /^First-boot setup: / }),
    "First-boot setup",
  );
  await user.click(option(ci, "User and SSH keys"));
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "View requests (JSON, CLI)" }));
  expect(screen.getByRole("tabpanel")).toHaveTextContent('"guest_agent": { "freeze_fs": true }');
});

// 계획 102-4: 공간 안에 만들면 공간의 네트워크가 먼저, 폴더 없는 것은 "공용" 묶음
it("lists a workspace's networks first and the rest under Shared", async () => {
  world();
  const space = folder("team-a", "workspace");
  const own = network("a-lan");
  mockLists({
    folder: [space],
    network: [network("lan"), { ...own, spec: { ...own.spec, folder: space.id } }],
  });
  open("blank", `folder=${space.id}`);
  const user = userEvent.setup();
  const dialog = await openPicker(
    user,
    await screen.findByRole("button", { name: "Add a NIC" }),
    "Add a NIC",
  );
  const shared = await within(dialog).findByRole("group", { name: "Shared" });
  expect(within(shared).getByRole("option", { name: /^lan/ })).toBeInTheDocument();
  expect(within(shared).queryByRole("option", { name: /^a-lan/ })).toBeNull();
  expect(option(dialog, "a-lan")).toBeInTheDocument();
});

it("checks with the server after a pause, shows problems on their slots and blocks Create on errors", async () => {
  world({ features: true });
  const seen: unknown[] = [];
  let reply: () => Response = () =>
    HttpResponse.json({
      ok: false,
      node: null,
      machine: null,
      cpu_model: null,
      ips: [],
      problems: [
        { at: "disks.0", code: "pool_space", message: "pool ceph is nearly full", level: "warn" },
        { at: "quota", code: "quota_exceeded", message: "over the quota", level: "error" },
      ],
    });
  server.use(
    http.post(apiUrl("/vm-checks"), async ({ request }) => {
      seen.push(await request.json());
      return reply();
    }),
  );
  open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  expect(
    await screen.findByText("Server check: 2 problems.", { selector: "p" }, { timeout: 3000 }),
  ).toBeInTheDocument();
  // 하나만 날았다(입력마다가 아니라 쉰 뒤).
  expect(seen).toHaveLength(1);
  expect(seen[0]).toMatchObject({
    name: "web",
    volumes: [{ name: "web-disk0", spec: { pool: "ceph" } }],
    rules: [],
  });
  const disk = block("Disk 1 (web-disk0)").closest<HTMLElement>("[data-vb]")!;
  expect(disk).toHaveAttribute("data-level", "warn");
  expect(within(disk).getByText("pool ceph is nearly full")).toBeInTheDocument();
  expect(slot(/^VM, 1 problem/)).toHaveAttribute("data-level", "error");
  // 만들기는 늘 누를 수 있다: 막는 문제가 있으면 보내지 않고 그 까닭(누르면 그 칸)을 보인다.
  await user.click(create());
  expect(
    screen.getByRole("button", { name: "Cannot create yet: over the quota" }),
  ).toBeInTheDocument();
  expect(status()).toHaveTextContent("Server check: 2 problems.");

  // 업그레이드 중(409 cluster_upgrading)은 알리기만 하고 만들기를 막지 않는다.
  reply = () =>
    HttpResponse.json({ code: "cluster_upgrading", message: "upgrading" }, { status: 409 });
  await user.type(screen.getByLabelText("Name"), "2");
  expect(await screen.findByText("Values changed; checking again.")).toBeInTheDocument();
  expect(
    await screen.findByText(/works after all nodes are upgraded/, {}, { timeout: 3000 }),
  ).toBeInTheDocument();
  expect(create()).toBeEnabled();
});

it("does not show a passed server check next to browser errors", async () => {
  world({ features: true });
  server.use(
    http.post(apiUrl("/vm-checks"), () =>
      HttpResponse.json({ ok: true, node: "n1", ips: [], problems: [] }),
    ),
  );
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  expect(
    await screen.findByText("Server check: passed.", { selector: "p" }, { timeout: 3000 }),
  ).toBeInTheDocument();
  await user.clear(screen.getByLabelText("Name"));
  expect(
    screen.getByText("Enter a name and the server checks whether the VM can be created."),
  ).toBeInTheDocument();
  expect(screen.queryByText("Server check: passed.", { selector: "p" })).toBeNull();
});

it("does not ask the server while the browser finds errors, or when a node lacks the feature", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    world({ features: false });
    open();
    // 이름이 없다(브라우저 오류) → 묻지 않는다.
    await screen.findByLabelText("Name");
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS * 2));
    expect(
      screen.getByText("Enter a name and the server checks whether the VM can be created."),
    ).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "web" } });
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS * 2));
    // 기능 `vm-check`가 없는 노드가 있다(msw가 모르는 요청은 실패한다 — 보내지 않았다).
    expect(screen.getByText(/works after all nodes are upgraded/)).toBeInTheDocument();
  } finally {
    vi.useRealTimers();
  }
});

describe("server check answers", () => {
  /** `/vm-checks`의 답을 바꿔 가며 이름을 짓는다. */
  async function ask(reply: () => Response | Promise<Response>) {
    world({ features: true });
    let asked = 0;
    server.use(
      http.post(apiUrl("/vm-checks"), () => {
        asked += 1;
        return reply();
      }),
    );
    open();
    await user_type_name();
    return () => asked;
  }
  const passed = () =>
    HttpResponse.json({ ok: true, node: "n1", ips: [], problems: [] }) as Response;

  it("says the folder refuses on 403, without blocking Create", async () => {
    await ask(() => HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }));
    expect(
      await screen.findByText("You may not create VMs in this folder.", {}, { timeout: 3000 }),
    ).toBeInTheDocument();
    expect(create()).toBeEnabled();
  });

  it("shows a failed check with the reason and checks again on Retry", async () => {
    let reply: () => Response = () =>
      HttpResponse.json({ code: "internal", message: "store is down" }, { status: 500 });
    const asked = await ask(() => reply());
    expect(
      await screen.findByText(/Could not check with the server/, {}, { timeout: 3000 }),
    ).toBeInTheDocument();
    expect(screen.getByText(/store is down/)).toBeInTheDocument();
    expect(create()).toBeEnabled();
    reply = passed;
    fireEvent.click(screen.getByRole("button", { name: "Check again" }));
    expect(
      await screen.findByText("Server check: passed.", { selector: "p" }, { timeout: 3000 }),
    ).toBeInTheDocument();
    expect(asked()).toBe(2);
  });

  it("tells an old server (no route) from another 404", async () => {
    let reply = () =>
      HttpResponse.json(
        { code: "not_found", message: "no API at POST /api/v1/vm-checks" },
        { status: 404 },
      );
    await ask(() => reply());
    expect(
      await screen.findByText(/works after all nodes are upgraded/, {}, { timeout: 3000 }),
    ).toBeInTheDocument();
    // 볼 수 없는 폴더의 404는 업그레이드가 아니다: 서버의 까닭을 보인다.
    reply = () =>
      HttpResponse.json({ code: "not_found", message: "folder /x not found" }, { status: 404 });
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "web2" } });
    expect(
      await screen.findByText(/folder \/x not found/, {}, { timeout: 3000 }),
    ).toBeInTheDocument();
    expect(screen.getByText(/Could not check with the server/)).toBeInTheDocument();
    expect(screen.queryByText(/works after all nodes are upgraded/)).toBeNull();
  });

  it("does not show a failure for a request cut off by a newer one", async () => {
    let first = true;
    const asked = await ask(async () => {
      if (first) {
        first = false;
        // 끊길 때까지 답하지 않는다.
        await new Promise(() => {});
      }
      return passed();
    });
    await waitFor(() => expect(asked()).toBe(1), { timeout: 3000 });
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "web2" } });
    await act(() => new Promise((r) => setTimeout(r, 50)));
    expect(screen.queryByText(/Could not check with the server/)).toBeNull();
    expect(
      await screen.findByText("Server check: passed.", { selector: "p" }, { timeout: 3000 }),
    ).toBeInTheDocument();
    expect(screen.queryByText(/Could not check with the server/)).toBeNull();
  });
});

it("creates the new volumes, then the zone rule, then the VM", async () => {
  world();
  const order: string[] = [];
  const bodies: Record<string, unknown> = {};
  server.use(
    http.post(apiUrl("/volumes"), async ({ request }) => {
      order.push("volume");
      bodies.volume = await request.json();
      return HttpResponse.json(task("t-vol", "volume-create", "v1"), { status: 202 });
    }),
    http.post(apiUrl("/placement-rules"), async ({ request }) => {
      order.push("rule");
      bodies.rule = await request.json();
      return HttpResponse.json({}, { status: 201 });
    }),
    http.post(apiUrl("/vms"), async ({ request }) => {
      order.push("vm");
      bodies.vm = await request.json();
      return HttpResponse.json(vm("web", "stopped"), { status: 201 });
    }),
  );
  const { queryClient } = open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  await choose(user, placement(), "Placement", "Zone b");
  expect(placement()).toHaveAccessibleName(/^Placement: Zone b/);
  await user.click(create());
  await waitFor(() => expect(order).toEqual(["volume"]));
  expect(bodies.volume).toEqual({
    name: "web-disk0",
    spec: { pool: "ceph", size_bytes: 20 * 1024 ** 3, format: "qcow2" },
  });
  // 볼륨 Task가 끝나야 규칙과 VM을 만든다.
  const done = {
    ...task("t-vol", "volume-create", "v1"),
    status: { state: "succeeded", error: null },
  };
  queryClient.setQueryData<List<Task>>(["list", "task"], { revision: 2, items: [done as Task] });
  expect(await screen.findByText("moved")).toBeInTheDocument();
  expect(order).toEqual(["volume", "rule", "vm"]);
  expect(bodies.rule).toEqual({
    name: "web-zone",
    spec: { kind: "node-affinity", vms: ["web"], node_tag: "zone=b", enabled: true },
  });
  expect(bodies.vm).toMatchObject({
    name: "web",
    spec: {
      cpu: { cores: 2 },
      memory_mib: 4096,
      disks: [{ volume: "web-disk0" }],
      nics: [{ network: "lan" }],
    },
  });
});

it("says what was already made when the VM cannot be created, and does not make it again", async () => {
  world();
  let volumes = 0;
  server.use(
    http.post(apiUrl("/volumes"), () => {
      volumes += 1;
      return HttpResponse.json(task("t-vol", "volume-create", "v1"), { status: 202 });
    }),
    http.post(apiUrl("/vms"), () =>
      HttpResponse.json({ code: "quota_exceeded", message: "over the quota" }, { status: 409 }),
    ),
  );
  const { queryClient } = open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  const done = {
    ...task("t-vol", "volume-create", "v1"),
    status: { state: "succeeded", error: null },
  };
  queryClient.setQueryData<List<Task>>(["list", "task"], { revision: 2, items: [done as Task] });
  await user.click(create());
  expect(await screen.findByRole("alert")).toHaveTextContent(/Already created: web-disk0\./);
  await user.click(create());
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("over the quota"));
  // 두 번째 실패에도 이미 만든 볼륨을 알린다.
  expect(screen.getByRole("alert")).toHaveTextContent(/Already created: web-disk0\./);
  expect(volumes).toBe(1);
});

it("does not make a created volume again after Undo past the failed create", async () => {
  world();
  let volumes = 0;
  let vms = 0;
  server.use(
    http.post(apiUrl("/volumes"), () => {
      volumes += 1;
      return HttpResponse.json(task("t-vol", "volume-create", "v1"), { status: 202 });
    }),
    http.post(apiUrl("/placement-rules"), async ({ request }) => {
      const body = (await request.json()) as { name: string };
      return HttpResponse.json({ ...body, id: "r1" }, { status: 201 });
    }),
    http.delete(apiUrl("/placement-rules/:key"), () => new HttpResponse(null, { status: 204 })),
    http.post(apiUrl("/vms"), () => {
      vms += 1;
      return HttpResponse.json(
        { code: "quota_exceeded", message: "over the quota" },
        { status: 409 },
      );
    }),
  );
  const { queryClient } = open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  await choose(user, placement(), "Placement", "Zone b");
  const done = {
    ...task("t-vol", "volume-create", "v1"),
    status: { state: "succeeded", error: null },
  };
  queryClient.setQueryData<List<Task>>(["list", "task"], { revision: 2, items: [done as Task] });
  await user.click(create());
  expect(await screen.findByRole("alert")).toHaveTextContent(/Already created: web-disk0/);
  // 되돌리기로 영역을 뺀다 — 디스크는 그 앞의 상태에서도 "있는 볼륨"이다.
  await user.click(screen.getByRole("button", { name: "Undo" }));
  expect(placement()).toHaveAccessibleName(/^Placement: Automatic/);
  // 목록이 새 볼륨을 받는다(watch).
  const listed = queryClient.getQueryData<List<Volume>>(["list", "volume"])!;
  queryClient.setQueryData<List<Volume>>(["list", "volume"], {
    revision: listed.revision + 1,
    items: [...listed.items, volume("web-disk0", "ceph")],
  });
  await user.click(create());
  await waitFor(() => expect(vms).toBe(2));
  expect(volumes).toBe(1);
});

it("reuses the zone rule of a failed create only while it is the same, and deletes a stale one", async () => {
  world({ features: true });
  const checks: { rules?: unknown[] }[] = [];
  const rules: unknown[] = [];
  const deleted: string[] = [];
  let vmReply = () =>
    HttpResponse.json({ code: "quota_exceeded", message: "over the quota" }, { status: 409 });
  server.use(
    http.post(apiUrl("/vm-checks"), async ({ request }) => {
      checks.push((await request.json()) as { rules?: unknown[] });
      return HttpResponse.json({ ok: true, node: null, ips: [], problems: [] });
    }),
    http.post(apiUrl("/placement-rules"), async ({ request }) => {
      const body = (await request.json()) as { name: string };
      rules.push(body);
      return HttpResponse.json({ ...body, id: `r${rules.length}` }, { status: 201 });
    }),
    http.delete(apiUrl("/placement-rules/:key"), ({ params }) => {
      deleted.push(String(params.key));
      return new HttpResponse(null, { status: 204 });
    }),
    http.post(apiUrl("/vms"), () => vmReply()),
  );
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  await choose(user, placement(), "Placement", "Zone b");
  await user.click(create());
  expect(await screen.findByRole("alert")).toHaveTextContent(/Already created: web-zone\./);
  // 만든 규칙은 확인 본문의 "만들 규칙"에서 빠진다(name_taken이 만들기를 막지 않게).
  await waitFor(() => expect(checks.at(-1)?.rules).toEqual([]), { timeout: 3000 });
  // 같은 것으로 다시: 규칙을 다시 만들지 않는다. 만든 것은 두 번째 실패에도 알린다.
  await user.click(create());
  await waitFor(() =>
    expect(screen.getByRole("alert")).toHaveTextContent(/Already created: web-zone\./),
  );
  expect(rules).toHaveLength(1);
  // hard → soft: 지난 규칙(r1)을 곧 지우고, 만들 때 새로 만든다.
  await openPicker(user, placement(), "Placement");
  await user.selectOptions(screen.getByLabelText("Zone b"), "soft");
  await waitFor(() => expect(deleted).toEqual(["r1"]));
  // 지운 뒤의 확인은 새 규칙(soft)을 "만들 규칙"으로 보낸다.
  await waitFor(
    () =>
      expect(checks.at(-1)?.rules).toEqual([
        expect.objectContaining({ spec: expect.objectContaining({ kind: "soft-node-affinity" }) }),
      ]),
    { timeout: 3000 },
  );
  vmReply = () => HttpResponse.json(vm("web", "stopped"), { status: 201 });
  await user.click(create());
  expect(await screen.findByText("moved")).toBeInTheDocument();
  expect(rules).toHaveLength(2);
  expect(rules[1]).toMatchObject({ name: "web-zone", spec: { kind: "soft-node-affinity" } });
});

it("deletes the zone rule of a failed create when the zone is removed or the VM renamed", async () => {
  world();
  const deleted: string[] = [];
  let made = 0;
  server.use(
    http.post(apiUrl("/placement-rules"), async ({ request }) => {
      made += 1;
      const body = (await request.json()) as { name: string };
      return HttpResponse.json({ ...body, id: `r${made}` }, { status: 201 });
    }),
    http.delete(apiUrl("/placement-rules/:key"), ({ params }) => {
      deleted.push(String(params.key));
      return new HttpResponse(null, { status: 204 });
    }),
    http.post(apiUrl("/vms"), () =>
      HttpResponse.json({ code: "quota_exceeded", message: "over the quota" }, { status: 409 }),
    ),
  );
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  await choose(user, placement(), "Placement", "Zone b");
  await user.click(create());
  expect(await screen.findByRole("alert")).toHaveTextContent(/Already created: web-zone\./);
  // 이름을 바꾸면 old 이름의 규칙(web-zone)을 지운다. 지운 것은 "이미 만든 것"에서 빠진다.
  await user.type(screen.getByLabelText("Name"), "2");
  await waitFor(() => expect(deleted).toEqual(["r1"]));
  expect(screen.getByRole("alert")).toHaveTextContent("over the quota");
  expect(screen.getByRole("alert")).not.toHaveTextContent("web-zone");
  await user.click(create());
  expect(await screen.findByRole("alert")).toHaveTextContent(/Already created: web2-zone\./);
  // 영역을 빼면(자동) 그 규칙도 지운다.
  await choose(user, placement(), "Placement", "Automatic");
  await waitFor(() => expect(deleted).toEqual(["r1", "r2"]));
});

it("waits for the old zone rule to go before checking, and deletes it again on Create", async () => {
  world({ features: true });
  const checks: { rules?: unknown[] }[] = [];
  const rules: { name: string }[] = [];
  let deletes = 0;
  let deleteOk = false;
  let vmOk = false;
  server.use(
    http.post(apiUrl("/vm-checks"), async ({ request }) => {
      checks.push((await request.json()) as { rules?: unknown[] });
      return HttpResponse.json({ ok: true, node: null, ips: [], problems: [] });
    }),
    http.post(apiUrl("/placement-rules"), async ({ request }) => {
      const body = (await request.json()) as { name: string };
      rules.push(body);
      return HttpResponse.json({ ...body, id: `r${rules.length}` }, { status: 201 });
    }),
    http.delete(apiUrl("/placement-rules/:key"), () => {
      deletes += 1;
      return deleteOk
        ? new HttpResponse(null, { status: 204 })
        : HttpResponse.json({ code: "internal", message: "store is down" }, { status: 500 });
    }),
    http.post(apiUrl("/vms"), () =>
      vmOk
        ? HttpResponse.json(vm("web", "stopped"), { status: 201 })
        : HttpResponse.json({ code: "quota_exceeded", message: "over the quota" }, { status: 409 }),
    ),
  );
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  await choose(user, placement(), "Placement", "Zone b");
  await user.click(create());
  expect(await screen.findByRole("alert")).toHaveTextContent(/Already created: web-zone\./);
  await waitFor(() => expect(checks.at(-1)?.rules).toEqual([]), { timeout: 3000 });
  const before = checks.length;
  // hard → soft: 지난 hard 규칙을 지우지 못했다 — 서버는 아직 그것으로 확인하니 묻지 않고 기다린다.
  await openPicker(user, placement(), "Placement");
  await user.selectOptions(screen.getByLabelText("Zone b"), "soft");
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Could not delete the placement rule web-zone left by the last try: The server failed: store is down",
  );
  expect(
    screen.getByText(
      "The server check waits until the placement rule left by the last try is deleted.",
    ),
  ).toBeInTheDocument();
  await act(() => new Promise((r) => setTimeout(r, CHECK_DELAY_MS * 2)));
  expect(checks).toHaveLength(before);
  // 만들기는 먼저 다시 지운다 — 또 못 지우면 멈추고 그 규칙을 알린다(새 규칙·VM을 보내지 않음).
  await user.click(create());
  await waitFor(() => expect(deletes).toBeGreaterThanOrEqual(2));
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Could not delete the placement rule web-zone left by the last try",
  );
  expect(rules).toHaveLength(1);
  // 지우면 새 규칙(soft)으로 만든다.
  deleteOk = true;
  vmOk = true;
  await user.click(create());
  expect(await screen.findByText("moved")).toBeInTheDocument();
  expect(rules).toHaveLength(2);
  expect(rules[1]).toMatchObject({ name: "web-zone", spec: { kind: "soft-node-affinity" } });
});

it("deletes the rule of a renamed VM again on Create and names it if that fails", async () => {
  world();
  const rules: { name: string }[] = [];
  const deleted: string[] = [];
  let deleteOk = false;
  let vms = 0;
  server.use(
    http.post(apiUrl("/placement-rules"), async ({ request }) => {
      const body = (await request.json()) as { name: string };
      rules.push(body);
      return HttpResponse.json({ ...body, id: `r${rules.length}` }, { status: 201 });
    }),
    http.delete(apiUrl("/placement-rules/:key"), ({ params }) => {
      if (!deleteOk) {
        return HttpResponse.json({ code: "internal", message: "store is down" }, { status: 500 });
      }
      deleted.push(String(params.key));
      return new HttpResponse(null, { status: 204 });
    }),
    http.post(apiUrl("/vms"), () => {
      vms += 1;
      return vms === 1
        ? HttpResponse.json({ code: "quota_exceeded", message: "over the quota" }, { status: 409 })
        : HttpResponse.json(vm("web2", "stopped"), { status: 201 });
    }),
  );
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  await choose(user, placement(), "Placement", "Zone b");
  await user.click(create());
  expect(await screen.findByRole("alert")).toHaveTextContent(/Already created: web-zone\./);
  await user.type(screen.getByLabelText("Name"), "2");
  await waitFor(() =>
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Could not delete the placement rule web-zone left by the last try",
    ),
  );
  // 만들기: web-zone을 다시 지우지 못하면 멈춘다(web2를 만들고 떠나면 web-zone이 말없이 남음).
  await user.click(create());
  await waitFor(() => expect(screen.getByRole("button", { name: "Create" })).toBeEnabled());
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Could not delete the placement rule web-zone left by the last try: The server failed: store is down",
  );
  expect(vms).toBe(1);
  expect(rules).toHaveLength(1);
  deleteOk = true;
  await user.click(create());
  expect(await screen.findByText("moved")).toBeInTheDocument();
  expect(deleted).toEqual(["r1"]);
  expect(rules.map((r) => r.name)).toEqual(["web-zone", "web2-zone"]);
});

it("does not navigate after the VM is created when the user already left", async () => {
  world();
  let release!: () => void;
  const wait = new Promise<void>((r) => (release = r));
  server.use(
    http.post(apiUrl("/vms"), async () => {
      await wait;
      return HttpResponse.json(vm("web", "stopped"), { status: 201 });
    }),
  );
  const { router } = open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  await user.click(create());
  await act(() => router.navigate("/elsewhere"));
  release();
  await act(() => new Promise((r) => setTimeout(r, 50)));
  expect(router.state.location.pathname).toBe("/elsewhere");
});

async function user_type_name() {
  await userEvent.setup().type(await screen.findByLabelText("Name"), "web");
}

describe("create here", () => {
  it("makes a security group from the NIC picker without leaving and puts it on the NIC", async () => {
    world();
    const sent: unknown[] = [];
    server.use(
      http.post(apiUrl("/security-groups"), async ({ request }) => {
        sent.push(await request.json());
        return HttpResponse.json({}, { status: 201 });
      }),
    );
    const { queryClient, router } = open();
    const user = userEvent.setup();
    await choose(
      user,
      await screen.findByRole("button", { name: "Add a NIC" }),
      "Add a NIC",
      "lan",
    );
    await openPicker(user, block("NIC 1 (lan)"), "NIC 1 (lan)");
    await user.click(screen.getByRole("button", { name: "New security group" }));
    const sheet = await screen.findByRole("dialog", { name: "New security group" });
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toEqual([expect.objectContaining({ name: "ssh-2" })]));
    expect(screen.queryByRole("dialog", { name: "New security group" })).toBeNull();
    expect(router.state.location.pathname).toBe("/vms/-new");
    // 목록에 나타나면 그 NIC에 걸린다
    mockLists({
      node: [NODE_A, NODE_B],
      "storage-pool": [CEPH, LOCAL],
      volume: [volume("spare", "ceph"), volume("tmpl-disk0", "ceph", { attached_to: TEMPLATE.id })],
      network: [network("lan"), network("tenant", true)],
      "security-group": [securityGroup("web"), securityGroup("ssh"), securityGroup("ssh-2")],
      "ha-group": [haGroup("pair", 1)],
      vm: [TEMPLATE],
    });
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(within(slot("NICs")).getByText("ssh-2")).toBeInTheDocument());
  });

  it("opens the network composer over the builder from the NIC picker", async () => {
    world();
    const { router } = open();
    const user = userEvent.setup();
    await openPicker(user, await screen.findByRole("button", { name: "Add a NIC" }), "Add a NIC");
    await user.click(screen.getByRole("button", { name: "New network" }));
    const sheet = await screen.findByRole("dialog", { name: /network/i }, { timeout: 4000 });
    // 만들기 뒤 고르기("만든 뒤")가 없다 — 만들면 닫히고 칸에 들어간다
    expect(within(sheet).queryByText("After creating")).toBeNull();
    expect(router.state.location.pathname).toBe("/vms/-new");
  });
});

it("explains the network terms from the NIC pickers at the topic of the NIC's network", async () => {
  world();
  open();
  const user = userEvent.setup();
  const guide = "Networking made easy";
  const add = await openPicker(
    user,
    await screen.findByRole("button", { name: "Add a NIC" }),
    "Add a NIC",
  );
  await user.click(within(add).getByRole("button", { name: "Explain the terms" }));
  const whole = await screen.findByRole("dialog", { name: guide });
  expect(within(whole).getByRole("tab", { name: "The whole path" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  // 창은 고르기 창 위에 뜨고, 닫아도 고르기 창은 그대로다.
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: guide })).toBeNull());
  await user.click(option(screen.getByRole("dialog", { name: "Add a NIC" }), "tenant"));
  const nic = await openPicker(user, block("NIC 1 (tenant)"), "NIC 1 (tenant)");
  await user.click(within(nic).getByRole("button", { name: "Explain the terms" }));
  const sdn = await screen.findByRole("dialog", { name: guide });
  expect(within(sdn).getByRole("tab", { name: "Overlay (SDN, OVN)" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  expect(within(sdn).getByRole("img", { name: /^Two SDN networks/ })).toBeInTheDocument();
});

it("deploys from a template with the clone request and keeps its devices fixed", async () => {
  world();
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl(`/vms/${TEMPLATE.id}/clone`), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(task("t-clone", "vm-clone", "from-tmpl"), { status: 202 });
    }),
  );
  open("template", `template=${TEMPLATE.id}`);
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "from-tmpl");
  expect(
    screen.getByText("Starting point: template tmpl (deployed as a copy)"),
  ).toBeInTheDocument();
  expect(block("Disk 1 (tmpl-disk0)")).toBeInTheDocument();
  // 배포는 디스크·NIC·CD를 더하지 못한다: 더하기 타일이 없다.
  expect(screen.queryByRole("button", { name: "Add a disk" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Add a NIC" })).toBeNull();
  expect(screen.getAllByText(/A template deployment keeps the template's disks/).length).toBe(1);
  // 배포는 HA·NIC 모델·노드 고정을 싣지 못한다: 고르지 못하고(까닭) 세부 칸에도 없다.
  const protection = await openPicker(
    user,
    screen.getByRole("button", { name: /^Protection: / }),
    "Protection",
  );
  expect(option(protection, "High availability")).toHaveAttribute("aria-disabled", "true");
  expect(
    within(protection).getAllByText(
      "A template deployment does not set HA. Turn it on after creating.",
    ).length,
  ).toBeGreaterThan(0);
  await user.keyboard("{Escape}");
  const nic = await openPicker(user, block("NIC 1 (lan)"), "NIC 1 (lan)");
  expect(within(nic).queryByLabelText("Model")).toBeNull();
  await user.keyboard("{Escape}");
  expect(
    screen.getByText("The server checks a template deployment when you create it."),
  ).toBeInTheDocument();
  await user.click(create());
  expect(await screen.findByText("moved")).toBeInTheDocument();
  expect(sent).toEqual([{ name: "from-tmpl", start: true }]);
});

it("keeps the advanced settings in a drawer, shows changed ones on a chip and sends them", async () => {
  world();
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "carry");
  await user.click(screen.getByRole("button", { name: "Advanced settings" }));
  const drawer = await screen.findByRole("dialog", { name: "Advanced settings" });
  // 그림·요약에 있는 칸(이름·코어·메모리·노드)은 서랍에 없다.
  expect(within(drawer).queryByLabelText("Name")).toBeNull();
  expect(within(drawer).queryByLabelText("Node")).toBeNull();
  await user.selectOptions(within(drawer).getByLabelText("Restart policy"), "on-failure");
  await user.keyboard("{Escape}");
  expect(
    screen.getByText("Changed in advanced settings: 1 field (restart policy)"),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "View requests (JSON, CLI)" }));
  expect(screen.getByRole("tabpanel")).toHaveTextContent('"restart": "on-failure"');
});

it("edits the device details and firmware of the picture in the advanced drawer", async () => {
  world();
  open("windows");
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "win");
  await screen.findByRole("button", { name: /^NIC 1 / });
  await user.click(screen.getByRole("button", { name: "Advanced settings" }));
  const drawer = await screen.findByRole("dialog", { name: "Advanced settings" });
  // 용도 카드가 켠 보안 부팅·TPM, 그림의 NIC가 서랍의 장치 칸에 있다(같은 값).
  expect(within(drawer).getByRole("switch", { name: "TPM 2.0" })).toBeChecked();
  const nic = within(drawer).getByRole("group", { name: "Network interface 1" });
  expect(within(nic).getByLabelText("Model")).toHaveValue("e1000e");
  await user.type(within(nic).getByLabelText("MAC address"), "52:54:00:12:34:56");
  await user.keyboard("{Escape}");
  expect(block("NIC 1 (lan)")).toHaveTextContent("e1000e");
  await user.click(screen.getByRole("button", { name: "View requests (JSON, CLI)" }));
  expect(screen.getByRole("tabpanel")).toHaveTextContent('"mac": "52:54:00:12:34:56"');
});

it("says in the advanced drawer why HA cannot run on the chosen node", async () => {
  world();
  open("linux");
  const user = userEvent.setup();
  await screen.findByRole("button", { name: /^NIC 1 / });
  await user.keyboard("{Escape}");
  await choose(user, placement(), "Placement", "node-b");
  await user.click(screen.getByRole("button", { name: "Advanced settings" }));
  const drawer = await screen.findByRole("dialog", { name: "Advanced settings" });
  expect(within(drawer).getByRole("switch", { name: "High availability (HA)" })).toBeDisabled();
  expect(
    within(drawer).getByText(/node-b has failed-node isolation \(fencing\) off/),
  ).toBeVisible();
});

it("shows the JSON and CLI of the same requests, with the password masked", async () => {
  world();
  open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  await user.click(screen.getByRole("button", { name: "View requests (JSON, CLI)" }));
  expect(screen.getByRole("tab", { name: "JSON" })).toHaveAttribute("aria-selected", "true");
  const json = screen.getByRole("tabpanel").textContent!;
  expect(json).toContain("# POST /api/v1/volumes");
  expect(json).toContain("# POST /api/v1/vms");
  expect(json.indexOf("/volumes")).toBeLessThan(json.indexOf("/api/v1/vms"));
  expect(screen.getByRole("button", { name: "Copy the JSON requests" })).toBeInTheDocument();
  await user.click(screen.getByRole("tab", { name: "CLI" }));
  expect(screen.getByRole("tabpanel")).toHaveTextContent(
    "orbivisorctl volume create web-disk0 --pool ceph --size 20G",
  );
  expect(screen.getByRole("tabpanel")).toHaveTextContent(/orbivisorctl vm create web/);
  // 고른 탭을 기억한다.
  expect(localStorage.getItem(`opl.${ADMIN.user}.vmBuilder.panel`)).toBe("cli");
});

describe("on a phone", () => {
  beforeEach(() => {
    vi.spyOn(window, "matchMedia").mockImplementation(
      (query: string) =>
        ({
          matches: query.includes("max-width"),
          media: query,
          addEventListener: () => {},
          removeEventListener: () => {},
        }) as unknown as MediaQueryList,
    );
  });

  it("opens the pickers as bottom drawers, and keeps Create in a bar", async () => {
    world();
    const { container } = open();
    const user = userEvent.setup();
    await screen.findByLabelText("Name");
    const drawer = await openPicker(
      user,
      screen.getByRole("button", { name: "Add a NIC" }),
      "Add a NIC",
    );
    expect(drawer).toHaveClass("vb-sheet");
    await expectNoAxeViolations(drawer);
    await user.click(option(drawer, "lan"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(block("NIC 1 (lan)")).toBeInTheDocument();
    expect(create().closest(".vb-bar")).not.toBeNull();
    await expectNoAxeViolations(container, { disable: ["region"] });
  });
});

it("has no axe violations with a full chassis and a picker open", async () => {
  world();
  const { container } = open("linux");
  const user = userEvent.setup();
  await quickVm(user);
  const dialog = await openPicker(user, block("NIC 1 (lan)"), "NIC 1 (lan)");
  expect(within(dialog).getByRole("listbox")).toBeInTheDocument();
  expect(block("NIC 1 (lan)").closest("[data-vb]")).toHaveAttribute("data-open");
  await expectNoAxeViolations(container, { disable: ["region"] });
  await expectNoAxeViolations(dialog);
});

it("reads in Korean", async () => {
  await i18n.changeLanguage("ko");
  world();
  open("");
  await cards("변경");
  expect(
    await screen.findByRole("heading", { name: "VM의 용도를 선택하세요" }),
  ).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: /^Linux 서버/ }));
  expect(screen.getByRole("button", { name: "생성" })).toBeInTheDocument();
  expect(screen.getByText("용도: Linux 서버")).toBeInTheDocument();
});

it("has the same builder strings in English and Korean", () => {
  const keys = (o: object, p = ""): string[] =>
    Object.entries(o).flatMap(([k, v]) =>
      typeof v === "object" ? keys(v as object, `${p}${k}.`) : [`${p}${k}`],
    );
  expect(keys(builderKo).sort()).toEqual(keys(builderEn).sort());
});

// ---- 계획 77-5 리뷰

describe("after the review of plan 77-5", () => {
  it("opens the OS picker over the picture after a Linux card, moves focus there and says so", async () => {
    world();
    const { container } = open("");
    await cards();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /^Linux server/ }));
    const heading = await screen.findByRole("heading", { name: "Pick the OS" });
    await waitFor(() => expect(heading).toHaveFocus());
    await expectNoAxeViolations(container, { disable: ["region"] });
    expect(document.querySelector("[role=status]")).toHaveTextContent("Starting as Linux server.");
    // 고르지 않으면 검사가 경고한다(만들기는 막지 않음).
    await user.click(screen.getByRole("button", { name: "Pick later" }));
    expect(screen.queryByRole("heading", { name: "Pick the OS" })).toBeNull();
    expect(
      screen.getAllByText(/Nothing to boot an OS from — attach an image or an ISO/).length,
    ).toBeGreaterThan(0);
    // 다시 열어 ISO를 넣으면 CD가 먼저 부팅하고 경고가 사라진다.
    await user.click(screen.getByRole("button", { name: "Pick the OS (image or ISO)" }));
    const picker = screen.getByRole("dialog", { name: "Pick the OS" });
    await user.click(option(picker, "alpine"));
    expect(bootOrder()[0]).toBe("CD 1");
    expect(screen.queryByText(/Nothing to boot an OS from/)).toBeNull();
  });

  it("starts a Linux card from a template, keeping the card's size", async () => {
    world();
    open("");
    await cards();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /^Database/ }));
    await user.click(await screen.findByRole("option", { name: /^tmpl/ }));
    expect(screen.queryByRole("heading", { name: "Pick the OS" })).toBeNull();
    expect(
      screen.getByText("Starting point: template tmpl (deployed as a copy)"),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "vCPUs 4" })).toHaveAttribute("aria-pressed", "true");
  });

  it("creates a card right away from the newest Linux template under a free name", async () => {
    world();
    const sent: unknown[] = [];
    server.use(
      http.post(apiUrl(`/vms/${TEMPLATE.id}/clone`), async ({ request }) => {
        sent.push(await request.json());
        return HttpResponse.json(task("t-clone", "vm-clone", "web"), { status: 202 });
      }),
    );
    open("");
    await cards();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Create now: web (tmpl)" }));
    expect(await screen.findByText("moved")).toBeInTheDocument();
    expect(sent).toEqual([expect.objectContaining({ name: "web" })]);
    // 설치가 필요한 카드에는 단추가 없다
    expect(screen.queryByRole("button", { name: /^Create now: .*windows/i })).toBeNull();
  });

  it("deploys a template right away from the template list", async () => {
    world();
    const sent: unknown[] = [];
    server.use(
      http.post(apiUrl(`/vms/${TEMPLATE.id}/clone`), async ({ request }) => {
        sent.push(await request.json());
        return HttpResponse.json(task("t-clone", "vm-clone", "tmpl-2"), { status: 202 });
      }),
    );
    open("");
    await cards();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /^From a template/ }));
    await user.click(screen.getByRole("button", { name: "Create now: tmpl-2" }));
    expect(await screen.findByText("moved")).toBeInTheDocument();
    expect(sent).toEqual([{ name: "tmpl-2", start: true }]);
  });

  it("offers no quick create without a Linux template", async () => {
    world();
    mockLists({ vm: [] });
    open("");
    await cards();
    await screen.findByRole("button", { name: /^Web server/ });
    await waitFor(() => expect(screen.getByRole("button", { name: /^Web server/ })).toBeEnabled());
    expect(screen.queryByRole("button", { name: /^Create now/ })).toBeNull();
  });

  it("sends a Windows card as Windows: TPM, Secure Boot, SATA, e1000e and an installer CD", async () => {
    world();
    const bodies: unknown[] = [];
    server.use(
      http.post(apiUrl("/volumes"), () =>
        HttpResponse.json(task("t-vol", "volume-create", "v1"), { status: 202 }),
      ),
      http.post(apiUrl("/vms"), async ({ request }) => {
        bodies.push(await request.json());
        return HttpResponse.json(vm("win", "stopped"), { status: 201 });
      }),
    );
    const { queryClient } = open("");
    await cards();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /^Windows 11 or Server/ }));
    const picker = screen.getByRole("dialog", { name: "Pick the OS" });
    expect(within(picker).getByText("Driver ISO (virtio-win, optional)")).toBeInTheDocument();
    await user.click(within(picker).getAllByRole("option", { name: /^alpine/ })[0]!);
    await user.click(within(picker).getByRole("button", { name: "Done" }));
    await user.type(screen.getByLabelText("Name"), "win");
    await user.click(create());
    const done = {
      ...task("t-vol", "volume-create", "v1"),
      status: { state: "succeeded", error: null },
    };
    queryClient.setQueryData<List<Task>>(["list", "task"], { revision: 2, items: [done as Task] });
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toMatchObject({
      spec: {
        machine: "q35",
        firmware: "uefi",
        secure_boot: true,
        tpm: true,
        disks: [{ bus: "sata" }],
        nics: [{ model: "e1000e" }],
        cdroms: [{ iso: "alpine", boot_order: 1 }],
      },
    });
  });

  it("sends a Windows card on an Arm-only cluster as Windows 11 ARM64: virt, virtio, guest_os and a driver CD", async () => {
    world({ nodes: [NODE_ARM] });
    const bodies: unknown[] = [];
    server.use(
      http.post(apiUrl("/volumes"), () =>
        HttpResponse.json(task("t-vol", "volume-create", "v1"), { status: 202 }),
      ),
      http.post(apiUrl("/vms"), async ({ request }) => {
        bodies.push(await request.json());
        return HttpResponse.json(vm("win", "stopped"), { status: 201 });
      }),
    );
    const { queryClient } = open("");
    await cards();
    const user = userEvent.setup();
    const card = await screen.findByRole("button", { name: /^Windows 11 or Server/ });
    await waitFor(() => expect(card).toBeEnabled());
    expect(card).toHaveTextContent("Windows 11 ARM64 on Arm nodes");
    await user.click(card);
    const picker = screen.getByRole("dialog", { name: "Pick the OS" });
    expect(within(picker).getByText("Windows 11 ARM64 installer ISO")).toBeInTheDocument();
    expect(within(picker).getByText("Driver ISO (virtio-win, required)")).toBeInTheDocument();
    await user.click(within(picker).getAllByRole("option", { name: /^alpine/ })[0]!);
    // 드라이버 ISO가 없으면 검사가 경고한다.
    expect(
      await screen.findAllByText(/Windows on Arm needs the virtio-win driver ISO/),
    ).not.toHaveLength(0);
    await user.click(within(picker).getAllByRole("option", { name: /^alpine/ })[1]!);
    await waitFor(() =>
      expect(screen.queryByText(/Windows on Arm needs the virtio-win driver ISO/)).toBeNull(),
    );
    await user.click(within(picker).getByRole("button", { name: "Done" }));
    await user.type(screen.getByLabelText("Name"), "win");
    await user.click(create());
    const done = {
      ...task("t-vol", "volume-create", "v1"),
      status: { state: "succeeded", error: null },
    };
    queryClient.setQueryData<List<Task>>(["list", "task"], { revision: 2, items: [done as Task] });
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toMatchObject({
      spec: {
        machine: "virt",
        firmware: "uefi",
        secure_boot: true,
        tpm: true,
        guest_os: "windows",
        disks: [{ bus: "virtio-blk" }],
        nics: [{ model: "virtio" }],
        cdroms: [{ iso: "alpine", boot_order: 1 }, { iso: "alpine" }],
      },
    });
  });

  it("waits for the lists before opening as a Linux server", async () => {
    world();
    let release!: () => void;
    const late = new Promise<void>((r) => (release = r));
    server.use(
      http.get(apiUrl("/storage-pools"), async () => {
        await late;
        return HttpResponse.json({ revision: 1, items: [CEPH, LOCAL] });
      }),
    );
    const { router } = open("");
    // 다 읽기 전에는 리눅스 서버를 얹지 않는다(기본 풀·네트워크를 고르지 못함)
    await screen.findByRole("heading", { name: "Create a virtual machine" });
    expect(screen.queryByRole("button", { name: "Create" })).toBeNull();
    expect(router.state.location.search).toBe("");
    release();
    await screen.findByText("Use: Linux server");
    const card = (await cards()).querySelector<HTMLButtonElement>('[data-purpose="linux"]')!;
    expect(card).toBeEnabled();
    expect(card).toHaveTextContent("2 vCPU · 4 GiB · disk 20 GiB");
  });

  it("says on the card and in the checks when no pool may take a disk", async () => {
    world();
    server.use(
      http.get(apiUrl("/permissions/mine"), () =>
        HttpResponse.json({
          all: false,
          root: ["system.read", "vm.create", "network.assign"],
          root_contents: ["system.read", "vm.create", "network.assign"],
          folders: {},
          contents: {},
          objects: [],
        }),
      ),
    );
    open("");
    await cards();
    const card = await screen.findByRole("button", { name: /^Linux server/ });
    await waitFor(() => expect(card).toHaveTextContent("no disk (no pool permission)"));
    await userEvent.click(card);
    expect(
      screen.getAllByText("No pool you may use, so no disk was attached.").length,
    ).toBeGreaterThan(0);
  });

  it("defaults to the cluster CPU model from a card without opening the drawer", async () => {
    world();
    server.use(
      http.get(apiUrl("/cpu/models"), () =>
        HttpResponse.json({
          arch: "x86_64",
          nodes: 2,
          models: [
            { name: "host", kind: "basic", usable: 2 },
            { name: "cluster", kind: "cluster", usable: 2, current: "Skylake-Server-v5" },
          ],
        }),
      ),
    );
    open("");
    await cards();
    const user = userEvent.setup();
    const card = await screen.findByRole("button", { name: /^Blank VM/ });
    await waitFor(() => expect(card).toBeEnabled());
    await user.click(card);
    await waitFor(() =>
      expect(within(slot(/^CPU & memory/)).getByText(/CPU cluster/)).toBeInTheDocument(),
    );
    await user.click(screen.getByRole("button", { name: "View requests (JSON, CLI)" }));
    expect(screen.getByRole("tabpanel")).toHaveTextContent('"model": "cluster"');
  });

  it("opens the drawer at the field of a problem fixed only there", async () => {
    world();
    open();
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Name"), "web");
    await user.click(screen.getByRole("button", { name: "Advanced settings" }));
    await user.type(await screen.findByLabelText("Maximum vCPUs"), "1");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await user.click(screen.getByRole("button", { name: /At least sockets × cores/ }));
    await screen.findByRole("dialog", { name: "Advanced settings" });
    await waitFor(() => expect(screen.getByLabelText("Maximum vCPUs")).toHaveFocus());
  });

  it("shows no guessed node when the server answered that none can take the VM", async () => {
    world({ features: true });
    server.use(
      http.post(apiUrl("/vm-checks"), () =>
        HttpResponse.json({
          ok: false,
          node: null,
          ips: [],
          problems: [
            {
              at: "placement",
              code: "no_node",
              level: "error",
              message: "no node can run this VM",
            },
          ],
        }),
      ),
    );
    open();
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Name"), "web");
    // 만든 뒤 켜기(기본)라 서버는 지금 놓을 노드를 고른다.
    expect(screen.getByLabelText("Start after creating")).toBeChecked();
    expect(
      await screen.findByText(
        "No node can take this VM now (reason below).",
        {},
        { timeout: CHECK_DELAY_MS + 2000 },
      ),
    ).toBeInTheDocument();
    expect(screen.queryByRole("meter")).toBeNull();
  });

  it("goes back to the cards when the template in the address is gone", async () => {
    world();
    open("template", "template=nope");
    expect(
      await screen.findByText(/The template in the address does not exist/),
    ).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "What will this VM run?" })).toBeInTheDocument();
  });

  it("starts the undo history at the card and keeps the typed name when changing the card", async () => {
    world();
    const { router } = open("");
    await cards();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /^Blank VM/ }));
    // 초점은 그림의 첫 칸 제목으로(눌린 카드가 사라져도 길을 잃지 않음)
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "CPU & memory" })).toHaveFocus(),
    );
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
    await user.type(screen.getByLabelText("Name"), "keep");
    await cards();
    expect(router.state.location.search).toBe("?purpose=blank");
    // 지난 카드에 초점이 돌아온다.
    await waitFor(() => expect(screen.getByRole("button", { name: /^Blank VM/ })).toHaveFocus());
    await user.click(screen.getByRole("button", { name: /^Install from ISO/ }));
    expect(screen.getByLabelText("Name")).toHaveValue("keep");
    expect(block("Disk 1 (keep-disk0)")).toBeInTheDocument();
  });

  it("tells a user who may not create VMs before they build one", async () => {
    world();
    server.use(
      http.get(apiUrl("/permissions/mine"), () =>
        HttpResponse.json({
          all: false,
          root: ["system.read"],
          root_contents: ["system.read"],
          folders: {},
          contents: {},
          objects: [],
        }),
      ),
    );
    open("");
    await cards();
    expect(
      await screen.findByText(/You have no folder where you may create VMs/),
    ).toBeInTheDocument();
  });

  it("makes a new volume in an LVM-thin pool as raw", async () => {
    world();
    const thin = pool("thin", {
      backend: { kind: "lvm-thin", vg: "vg", thinpool: "tp" },
    } as Partial<typeof CEPH.spec>);
    const nodeA = {
      ...NODE_A,
      status: { ...NODE_A.status, pools: { thin: poolState("thin") } },
    };
    mockLists({
      node: [nodeA],
      "storage-pool": [thin],
      network: [network("lan")],
      vm: [TEMPLATE],
    });
    const bodies: unknown[] = [];
    server.use(
      http.get(apiUrl("/placement"), () => HttpResponse.json({ leader: "x", nodes: LOADS })),
      http.post(apiUrl("/volumes"), async ({ request }) => {
        bodies.push(await request.json());
        return HttpResponse.json(task("t-vol", "volume-create", "v1"), { status: 202 });
      }),
    );
    open("iso");
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Name"), "raw");
    await user.click(create());
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toMatchObject({ spec: { pool: "thin", format: "raw" } });
  });

  it("does not create the VM when the user leaves while the new volume is still being made", async () => {
    world();
    let vms = 0;
    server.use(
      http.post(apiUrl("/volumes"), () =>
        HttpResponse.json(task("t-vol", "volume-create", "v1"), { status: 202 }),
      ),
      http.post(apiUrl("/vms"), () => {
        vms += 1;
        return HttpResponse.json(vm("web", "stopped"), { status: 201 });
      }),
    );
    const { router, queryClient } = open("iso");
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Name"), "web");
    await user.click(create());
    await act(() => router.navigate("/elsewhere"));
    const done = {
      ...task("t-vol", "volume-create", "v1"),
      status: { state: "succeeded", error: null },
    };
    queryClient.setQueryData<List<Task>>(["list", "task"], { revision: 2, items: [done as Task] });
    await act(() => new Promise((r) => setTimeout(r, 50)));
    expect(vms).toBe(0);
  });
});

describe("picking an OS that is not there yet", () => {
  const made = (more: Volume[]) =>
    mockLists({
      node: [NODE_A, NODE_B],
      "storage-pool": [CEPH, LOCAL],
      volume: [isoVolume("alpine", "ceph"), ...more],
      network: [network("lan")],
      vm: [TEMPLATE],
    });
  const osImage = (name: string): Volume => ({
    ...volume(name, "ceph"),
    labels: { [ROLE_LABEL]: "image" },
  });
  /** 서랍에서 URL로 받는다 */
  async function download(user: ReturnType<typeof userEvent.setup>, title: string, url: string) {
    const sheet = await screen.findByRole("dialog", { name: title }, { timeout: 4000 });
    await user.type(await within(sheet).findByLabelText("Or download from URL"), url);
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
  }

  /** OS 고르기 창 — 용도를 정해 열면 스스로 열리고(`first`), 그 뒤에는 단추로 연다 */
  async function picker(user: ReturnType<typeof userEvent.setup>, first = false) {
    if (!first) {
      await user.click(await screen.findByRole("button", { name: "Pick the OS (image or ISO)" }));
    }
    return screen.findByRole("dialog", { name: "Pick the OS" });
  }

  it("adds an OS image over the form, keeps what was typed and puts the image in the disk", async () => {
    world();
    const sent: unknown[] = [];
    server.use(
      http.post(apiUrl("/volumes/download"), async ({ request }) => {
        sent.push(await request.json());
        return HttpResponse.json(task("t-get", "volume-download", "noble"), { status: 202 });
      }),
    );
    const { queryClient, router } = open("linux");
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Name"), "web");
    const os = await picker(user);
    expect(within(os).queryByRole("link")).toBeNull();
    await user.click(within(os).getByRole("button", { name: "Upload or download an OS image" }));
    await download(user, "Upload or download an OS image", "https://example.com/noble.qcow2");
    await waitFor(() =>
      expect(sent).toEqual([expect.objectContaining({ name: "noble", image: true })]),
    );
    // 서랍이 닫히고 쓰던 화면으로 돌아온다
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(router.state.location.pathname).toBe("/vms/-new");
    expect(screen.getByLabelText("Name")).toHaveValue("web");
    expect(screen.getByText(/^noble is not ready yet/)).toBeVisible();
    made([osImage("noble")]);
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(slot("Disks")).toHaveTextContent("image noble"));
    expect(screen.queryByText(/^noble is not ready yet/)).toBeNull();
    expect(screen.getByLabelText("Name")).toHaveValue("web");
  });

  it("does not replace an OS picked while the image was being made", async () => {
    world();
    server.use(
      http.post(apiUrl("/volumes/download"), () =>
        HttpResponse.json(task("t-get", "volume-download", "noble"), { status: 202 }),
      ),
    );
    made([osImage("jammy")]);
    const { queryClient } = open("linux");
    const user = userEvent.setup();
    await user.click(
      within(await picker(user, true)).getByRole("button", {
        name: "Upload or download an OS image",
      }),
    );
    await download(user, "Upload or download an OS image", "https://example.com/noble.qcow2");
    await screen.findByText(/^noble is not ready yet/);
    await user.click(option(await picker(user), "jammy"));
    made([osImage("jammy"), osImage("noble")]);
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(screen.queryByText(/^noble is not ready yet/)).toBeNull());
    expect(slot("Disks")).toHaveTextContent("image jammy");
    expect(slot("Disks")).not.toHaveTextContent("noble");
  });

  it(
    "puts two ISOs made at once in their own drives, whichever is ready first",
    { timeout: 15_000 },
    async () => {
      world();
      server.use(
        http.post(apiUrl("/volumes/download"), () =>
          HttpResponse.json(task("t-get", "volume-download", "x"), { status: 202 }),
        ),
      );
      const { queryClient } = open("windows");
      const user = userEvent.setup();
      const add = async (label: string, url: string, first = false) => {
        await user.click(within(await picker(user, first)).getByRole("button", { name: label }));
        await download(user, label, url);
      };
      await add("Upload or download an ISO", "https://example.com/win11.iso", true);
      await screen.findByText(/^win11 is not ready yet/);
      await add("Upload or download a driver ISO", "https://example.com/virtio-win.iso");
      await screen.findByText(/^virtio-win is not ready yet/);
      made([isoVolume("virtio-win", "ceph")]);
      await act(() => queryClient.invalidateQueries());
      await waitFor(() => expect(screen.queryByText(/^virtio-win is not ready yet/)).toBeNull());
      made([isoVolume("virtio-win", "ceph"), isoVolume("win11", "ceph")]);
      await act(() => queryClient.invalidateQueries());
      await waitFor(() => expect(screen.queryByText(/^win11 is not ready yet/)).toBeNull());
      expect(block("CD drive 1 (win11)")).toBeInTheDocument();
      expect(block("CD drive 2 (virtio-win)")).toBeInTheDocument();
    },
  );
});

describe("leaving the form", () => {
  it("asks first when something was entered", async () => {
    world();
    const { router } = open();
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Name"), "web");
    await user.click(screen.getByRole("link", { name: "Cancel" }));
    const ask = await screen.findByRole("alertdialog", { name: "Discard what you entered?" });
    await user.click(within(ask).getByRole("button", { name: "Cancel" }));
    expect(router.state.location.pathname).toBe("/vms/-new");
    expect(screen.getByLabelText("Name")).toHaveValue("web");
    await user.click(screen.getByRole("link", { name: "Cancel" }));
    await user.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Discard" }),
    );
    expect(await screen.findByText("moved")).toBeInTheDocument();
  });

  it("does not ask when nothing was entered", async () => {
    world();
    open("linux");
    await screen.findByLabelText("Name");
    await userEvent.click(screen.getByRole("link", { name: "Cancel" }));
    expect(await screen.findByText("moved")).toBeInTheDocument();
  });
});
