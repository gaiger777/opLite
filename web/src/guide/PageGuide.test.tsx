// 계획 116: "이 화면" 안내 — 모든 메뉴 화면에 문구가 있고, 처음 할 일은 실제 상태로 체크되며, 접으면 기억한다
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { CHAPTERS } from "@/guide/path";
import { type DiagramId, DIAGRAM_IDS } from "@/help/diagramIds";
import { type Flow, FLOWS } from "@/help/diagrams/flows";
import i18n from "@/i18n";
import { GROUPS } from "@/layout/nav";
import { pool, vm, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";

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

it("builds the learning path from menu pages, each at most once", () => {
  const pages = new Set(GROUPS.flatMap((g) => g.items.flatMap((i) => i.pages.map((p) => p.to))));
  const units = CHAPTERS.flatMap((c) => c.units);
  expect(units.filter((u) => !pages.has(u))).toEqual([]);
  expect(new Set(units).size).toBe(units.length);
  for (const lng of ["ko", "en"]) {
    for (const c of CHAPTERS) {
      expect(i18n.exists(`pageGuide.learn.chapter.${c.id}.title`, { lng })).toBe(true);
      expect(i18n.exists(`pageGuide.learn.chapter.${c.id}.goal`, { lng })).toBe(true);
    }
  }
});

it("shows the picture and explanation of the page, its place in the learning path, and hides all guides on request", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(
    <>
      <PageHeader nav="/load-balancers" />
      <EmptyState title="No load balancers." diagram="loadBalancer" />
      <EmptyState title="No rules." diagram="securityGroup" />
    </>,
  );
  const guide = await screen.findByRole("region", { name: "About this page" });
  expect(await within(guide).findByRole("img", { name: /Load balancer diagram/ })).toBeVisible();
  for (const name of ["What is it", "When to use it", "How it works", "Watch out"]) {
    expect(within(guide).getByRole("heading", { name })).toBeInTheDocument();
  }
  expect(within(guide).getByRole("link", { name: /Learning path: .* 6\/7/ })).toHaveAttribute(
    "href",
    "/learn?unit=load-balancers",
  );
  // 같은 그림은 한 번만, 다른 그림은 빈 상태에 그대로
  const empty = (title: string) =>
    screen.getByText(title).closest<HTMLElement>("[data-slot=empty-state]")!;
  expect(within(empty("No load balancers.")).queryByRole("img")).not.toBeInTheDocument();
  expect(await within(empty("No rules.")).findByRole("img")).toBeInTheDocument();
  await user.click(within(guide).getByRole("button", { name: "Hide on every page" }));
  expect(document.documentElement.dataset.guides).toBe("off");
  delete document.documentElement.dataset.guides;
  localStorage.clear();
});

it("opens a guide that was collapsed when it was only one line", async () => {
  mockLists({});
  localStorage.setItem(`opl.${ADMIN.user}.guide./volumes`, "closed");
  renderPage(<PageHeader nav="/volumes" />);
  expect(await screen.findByRole("region", { name: "About this page" })).toBeVisible();
  localStorage.clear();
});

it("checks first steps from the real state, links the rest and remembers when collapsed", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  const user = userEvent.setup();
  const first = renderPage(<PageHeader nav="/volumes" />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  const pool_ = guide.querySelector<HTMLElement>('[data-guide-step="pool"]')!;
  await within(pool_).findByText("Done");
  // 다 한 일은 줄을 긋지 않고 표만 단다(링크도 없다)
  expect(pool_.querySelector(".line-through")).toBeNull();
  expect(within(pool_).queryByRole("link")).not.toBeInTheDocument();
  // 이 화면 자신의 만들기는 링크 없이 글로만 — 그 단추는 화면 머리에 하나만 있다
  const disk = guide.querySelector<HTMLElement>('[data-guide-step="disk"]')!;
  expect(disk).toHaveTextContent("Create an empty volume");
  expect(within(disk).queryByRole("link")).not.toBeInTheDocument();
  await user.click(within(guide).getByRole("button", { name: /Collapse the guide/ }));
  expect(screen.queryByRole("region", { name: "About this page" })).not.toBeInTheDocument();
  first.unmount();
  renderPage(<PageHeader nav="/volumes" />);
  const reopen = await screen.findByRole("button", { name: "About this page" });
  expect(screen.queryByRole("region", { name: "About this page" })).not.toBeInTheDocument();
  await user.click(reopen);
  expect(await screen.findByRole("region", { name: "About this page" })).toBeVisible();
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
  const first = renderPage(<PageHeader nav="/images" />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  expect(
    await within(guide).findByRole("link", { name: "Make a VM from an image — ubuntu" }),
  ).toHaveAttribute("href", "/vms/-new?purpose=image&image=ubuntu");
  first.unmount();

  mockLists({ volume: [] });
  renderPage(<PageHeader nav="/images" />);
  const empty = await screen.findByRole("region", { name: "About this page" });
  const row = empty.querySelector<HTMLElement>('[data-guide-step="imageVm"]')!;
  await within(row).findByText("Make a VM from an image");
  expect(within(row).queryByRole("link")).not.toBeInTheDocument();
  // 링크가 없는 할 일은 왜 없는지 말한다
  expect(row).toHaveTextContent("available after you upload an image");
});

it("shows the backup step on the backups page as plain text, not a link back to the same page", async () => {
  mockLists({ backup: [] });
  renderPage(<PageHeader nav="/backups" />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  const row = guide.querySelector<HTMLElement>('[data-guide-step="backup"]')!;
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
  const first = renderPage(<PageHeader nav="/ha-groups" />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  expect(
    await within(guide).findByRole("link", {
      name: /Turn on HA for a VM \(HA column in the VM list\)/,
    }),
  ).toHaveAttribute("href", "/vms");
  first.unmount();

  // HA가 켜진 VM이 하나라도 있으면 다 한 일이다(옛 `true`도, 정책 객체도)
  mockLists({ vm: [withId(vm("db", "running"), 1, true)] });
  const second = renderPage(<PageHeader nav="/ha-groups" />);
  const doneGuide = await screen.findByRole("region", { name: "About this page" });
  const doneRow = doneGuide.querySelector<HTMLElement>('[data-guide-step="haVm"]')!;
  await within(doneRow).findByText("Done");
  second.unmount();

  mockLists({ vm: [] });
  renderPage(<PageHeader nav="/ha-groups" />);
  const empty = await screen.findByRole("region", { name: "About this page" });
  const row = empty.querySelector<HTMLElement>('[data-guide-step="haVm"]')!;
  await within(row).findByText("Turn on HA for a VM (HA column in the VM list)");
  expect(within(row).queryByRole("link")).not.toBeInTheDocument();
  expect(row).toHaveTextContent("available after you create a VM");
});
