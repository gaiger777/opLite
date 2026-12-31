// 화면 설명(계획 116·198, 사용자 2026-12-31): 모든 메뉴 화면에 문구가 있고, 제목 옆 ⓘ가 여는 오른쪽 패널에 그림·설명·시작 단계가
// 보이며, 사용자의 권한에 따라 내용이 다르다
import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { PAGE_PRIVILEGES } from "@/guide/access";
import { CHAPTERS } from "@/guide/path";
import { type DiagramId, DIAGRAM_IDS } from "@/help/diagramIds";
import { type Flow, FLOWS } from "@/help/diagrams/flows";
import { closeHelp } from "@/help/help";
import { HelpPanel } from "@/help/HelpPanel";
import i18n from "@/i18n";
import { GROUPS } from "@/layout/nav";
import { pool, vm, volume } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import "@/permissions/strings";

afterEach(() => act(closeHelp));

/** 화면 머리의 ⓘ를 눌러 오른쪽 패널을 연다 */
async function openInfo(nav: string, options: Parameters<typeof renderPage>[1] = {}) {
  const view = renderPage(
    <>
      <PageHeader nav={nav} />
      <HelpPanel />
    </>,
    options,
  );
  await userEvent.setup().click(await screen.findByRole("button", { name: /^Help: About / }));
  const panel = await screen.findByRole("dialog", { name: /^About / });
  await within(panel).findByRole("heading", { name: "What is it" });
  const close = () => {
    act(closeHelp);
    view.unmount();
  };
  return { panel, close };
}
const step = (panel: HTMLElement, id: string) =>
  panel.querySelector<HTMLElement>(`[data-guide-step="${id}"]`)!;

it("explains every menu page with a picture in both languages", () => {
  const missing: string[] = [];
  for (const group of GROUPS) {
    for (const item of group.items) {
      for (const page of item.pages) {
        for (const lng of ["ko", "en"]) {
          for (const part of ["what", "how", "when"]) {
            const key = `helpInfo.${page.help}.page.${part}`;
            if (!i18n.exists(key, { lng })) missing.push(`${lng} ${page.to} ${part}`);
          }
          const diagram = i18n.getFixedT(lng)(`helpInfo.${page.help}.page.diagram`) as DiagramId;
          if (!DIAGRAM_IDS.includes(diagram)) missing.push(`${lng} ${page.to} diagram`);
        }
      }
    }
  }
  expect(missing).toEqual([]);
});

it("has a text in both languages for every box and arrow of the flow diagrams", () => {
  const missing: string[] = [];
  for (const [id, flow] of Object.entries(FLOWS) as [string, Flow][]) {
    const names = flow.flatMap((part) =>
      typeof part === "string" ? [part] : part.map(([b]) => b),
    );
    for (const name of [...names, "alt", "note"]) {
      for (const lng of ["ko", "en"]) {
        const key = `helpInfo.diagram.${id}.${name}`;
        if (!i18n.exists(key, { lng })) missing.push(`${lng} ${key}`);
      }
    }
  }
  expect(missing).toEqual([]);
});

it("builds the manual from menu pages, each at most once", () => {
  const pages = new Set(GROUPS.flatMap((g) => g.items.flatMap((i) => i.pages.map((p) => p.to))));
  const units = CHAPTERS.flatMap((c) => c.units);
  expect(units.filter((u) => !pages.has(u))).toEqual([]);
  expect(new Set(units).size).toBe(units.length);
  for (const lng of ["ko", "en"]) {
    for (const c of CHAPTERS) {
      expect(i18n.exists(`pageGuide.manual.chapter.${c.id}.title`, { lng })).toBe(true);
      expect(i18n.exists(`pageGuide.manual.chapter.${c.id}.goal`, { lng })).toBe(true);
    }
  }
});

it("tells users without a permission what to check on every page they cannot change", () => {
  const topics = new Set(GROUPS.flatMap((g) => g.items.flatMap((i) => i.pages.map((p) => p.help))));
  topics.add("flowSuggestions"); // 방화벽 화면 안의 탭(`FirewallHeader`)
  const missing: string[] = [];
  for (const [topic, privileges] of Object.entries(PAGE_PRIVILEGES)) {
    if (!topics.has(topic)) missing.push(`${topic}: not a menu page`);
    for (const lng of ["ko", "en"]) {
      if (!i18n.exists(`helpInfo.${topic}.page.view`, { lng })) missing.push(`${lng} ${topic}`);
      for (const p of privileges) {
        if (!i18n.exists(`roleInfo.privilege.${p}.name`, { lng })) missing.push(`${lng} ${p}`);
      }
    }
  }
  expect(missing).toEqual([]);
});

it("keeps the page free of explanations and opens them on the right from the ⓘ", async () => {
  mockLists({});
  const { panel } = await openInfo("/load-balancers");
  expect(screen.queryByRole("region", { name: "About this page" })).not.toBeInTheDocument();
  expect(await within(panel).findByRole("img", { name: /Load balancer diagram/ })).toBeVisible();
  for (const name of ["What is it", "When to use it", "How it works", "Watch out"]) {
    expect(within(panel).getByRole("heading", { name })).toBeInTheDocument();
  }
  expect(within(panel).queryByRole("heading", { name: "What to check on this page" })).toBeNull();
  expect(within(panel).getByRole("button", { name: /Read in Help: / })).toBeVisible();
  await expectNoAxeViolations(panel);
});

it("shows a viewer what to check instead of how to change things", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  const { panel } = await openInfo("/volumes", { as: { ...ADMIN, role: "viewer" } });
  expect(
    await within(panel).findByRole("heading", { name: "What to check on this page" }),
  ).toBeVisible();
  expect(within(panel).getByRole("heading", { name: "View only" })).toBeVisible();
  expect(panel.querySelector("[data-help-access]")).toHaveTextContent("ask an administrator");
  expect(within(panel).queryByRole("heading", { name: "Watch out" })).not.toBeInTheDocument();
  expect(panel.querySelector("[data-guide-step]")).toBeNull();
});

it("lists what an operator may and may not do on a page", async () => {
  mockLists({});
  const { panel } = await openInfo("/vms", { as: { ...ADMIN, role: "operator" } });
  const access = panel.querySelector<HTMLElement>("[data-help-access]")!;
  const [can, cannot] = [/^You can: /, /^You have no permission to: /].map((name) =>
    [...access.querySelectorAll("p")].find((p) => name.test(p.textContent!))!,
  );
  const name = (p: string) => i18n.t(`roleInfo.privilege.${p}.name`);
  expect(can).toHaveTextContent(name("vm.create"));
  expect(can).not.toHaveTextContent(name("vm.export"));
  expect(cannot).toHaveTextContent(name("vm.export"));
  // 바꿀 수 있는 화면이므로 설명은 그대로다
  expect(within(panel).getByRole("heading", { name: "When to use it" })).toBeInTheDocument();
});

it("checks first steps from the real state and links the rest", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  const { panel } = await openInfo("/volumes");
  await within(step(panel, "pool")).findByText("Done");
  // 다 한 일은 줄을 긋지 않고 표만 단다(링크도 없다)
  expect(step(panel, "pool").querySelector(".line-through")).toBeNull();
  expect(within(step(panel, "pool")).queryByRole("link")).not.toBeInTheDocument();
  // 이 화면 자신의 만들기는 링크 없이 글로만 — 그 단추는 화면 머리에 하나만 있다
  expect(step(panel, "disk")).toHaveTextContent("Create an empty volume");
  expect(within(step(panel, "disk")).queryByRole("link")).not.toBeInTheDocument();
  // 관리자는 모두 할 수 있으므로 권한 안내가 없다
  expect(panel.querySelector("[data-help-access]")).toBeNull();
});

it("links the image step to making a VM from the newest ready image, and shows plain text without one", async () => {
  const image = (name: string, id: string, phase: "ready" | "pending" = "ready") => ({
    ...volume(name, "local", { phase }),
    id,
    labels: { "orbivisor.io/role": "image" },
  });
  mockLists({
    volume: [
      image("alma", "019a0f3c-0000-7000-8002-000000000001"),
      image("ubuntu", "019a0f3c-0000-7000-8002-000000000002"),
      image("debian", "019a0f3c-0000-7000-8002-000000000003", "pending"),
    ],
  });
  const { panel, close } = await openInfo("/images");
  expect(
    await within(panel).findByRole("link", { name: "Make a VM from an image — ubuntu" }),
  ).toHaveAttribute("href", "/vms/-new?purpose=image&image=ubuntu");
  close();

  mockLists({ volume: [] });
  const row = step((await openInfo("/images")).panel, "imageVm");
  await within(row).findByText("Make a VM from an image");
  expect(within(row).queryByRole("link")).not.toBeInTheDocument();
  // 링크가 없는 할 일은 왜 없는지 말한다
  expect(row).toHaveTextContent("available after you upload an image");
});

it("shows the backup step on the backups page as plain text, not a link back to the same page", async () => {
  mockLists({ backup: [] });
  const row = step((await openInfo("/backups")).panel, "backup");
  await within(row).findByText("Check the first backup");
  expect(within(row).queryByRole("link")).not.toBeInTheDocument();
  expect(row).toHaveTextContent("appears in this list after a backup schedule runs");
});

it("drops the empty state's Learn more when the page header already opens the same help", async () => {
  mockLists({});
  const first = renderPage(
    <>
      <PageHeader nav="/vms" />
      <EmptyState title="No VMs." help="vms.page" />
    </>,
  );
  const empty = (await screen.findByText("No VMs.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(within(empty).queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  first.unmount();

  // 다른 주제(또는 화면 머리가 없는 곳)는 그대로 둔다
  renderPage(
    <>
      <PageHeader nav="/vms" />
      <EmptyState title="No rules." help="securityGroups.rules" />
    </>,
  );
  const other = (await screen.findByText("No rules.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(within(other).getByRole("button", { name: "Learn more" })).toBeInTheDocument();
});

it("links the HA step to the VM list, and shows plain text without a VM", async () => {
  const withId = (v: ReturnType<typeof vm>, n: number, ha?: boolean) => ({
    ...v,
    id: `019a0f3c-0000-7000-8000-00000000000${n}`,
    spec: { ...v.spec, ha },
  });
  mockLists({
    vm: [
      withId(vm("db", "running"), 1),
      withId(vm("web", "running"), 2),
      withId(vm("cache", "running"), 3, false),
    ],
  });
  const first = await openInfo("/ha-groups");
  expect(
    await within(first.panel).findByRole("link", {
      name: /Turn on HA for a VM \(HA column in the VM list\)/,
    }),
  ).toHaveAttribute("href", "/vms");
  first.close();

  // HA가 켜진 VM이 하나라도 있으면 다 한 일이다(옛 `true`도, 정책 객체도)
  mockLists({ vm: [withId(vm("db", "running"), 1, true)] });
  const second = await openInfo("/ha-groups");
  await within(step(second.panel, "haVm")).findByText("Done");
  second.close();

  mockLists({ vm: [] });
  const row = step((await openInfo("/ha-groups")).panel, "haVm");
  await within(row).findByText("Turn on HA for a VM (HA column in the VM list)");
  expect(within(row).queryByRole("link")).not.toBeInTheDocument();
  expect(row).toHaveTextContent("available after you create a VM");
});
