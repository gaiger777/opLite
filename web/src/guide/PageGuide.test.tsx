// 계획 116: "이 화면" 안내 — 모든 메뉴 화면에 문구가 있고, 처음 할 일은 실제 상태로 체크되며, 접으면 기억한다
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { guideId } from "@/guide/steps";
import i18n from "@/i18n";
import { GROUPS } from "@/layout/nav";
import { pool, vm, volume } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";

it("has guide text for every menu page in both languages", () => {
  const missing: string[] = [];
  for (const group of GROUPS) {
    for (const item of group.items) {
      for (const page of item.pages) {
        if (page.to.includes("?")) continue;
        const key = `pageGuide.page.${guideId(page.to)}.how`;
        for (const lng of ["ko", "en"]) {
          if (!i18n.exists(key, { lng })) missing.push(`${lng} ${page.to}`);
        }
      }
    }
  }
  expect(missing).toEqual([]);
});

it("checks first steps from the real state, links the rest and remembers when collapsed", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  const user = userEvent.setup();
  const first = renderPage(<PageHeader nav="/volumes" help="volumes" intro="Disks of VMs." />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  expect(guide).toHaveTextContent("Disks of VMs.");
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
  renderPage(<PageHeader nav="/volumes" help="volumes" intro="Disks of VMs." />);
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
  const first = renderPage(<PageHeader nav="/images" help="images" intro="Images." />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  expect(
    await within(guide).findByRole("link", { name: "Make a VM from an image — ubuntu" }),
  ).toHaveAttribute("href", "/vms/-new?purpose=image&image=ubuntu");
  first.unmount();

  mockLists({ volume: [] });
  renderPage(<PageHeader nav="/images" help="images" intro="Images." />);
  const empty = await screen.findByRole("region", { name: "About this page" });
  const row = empty.querySelector<HTMLElement>('[data-guide-step="imageVm"]')!;
  await within(row).findByText("Make a VM from an image");
  expect(within(row).queryByRole("link")).not.toBeInTheDocument();
  // 링크가 없는 할 일은 왜 없는지 말한다
  expect(row).toHaveTextContent("available after you upload an image");
});

it("shows the backup step on the backups page as plain text, not a link back to the same page", async () => {
  mockLists({ backup: [] });
  renderPage(<PageHeader nav="/backups" help="backups" intro="Backups." />);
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
      <PageHeader nav="/vms" help="vms" intro="VMs." />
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
      <PageHeader nav="/vms" help="vms" intro="VMs." />
      <EmptyState title="No rules." help="securityGroups.rules" />
    </>,
  );
  const other = (await screen.findByText("No rules.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(within(other).getByRole("button", { name: "Learn more" })).toBeInTheDocument();
});

it("links the HA step to editing the newest VM without HA, and shows plain text without a VM", async () => {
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
  const first = renderPage(<PageHeader nav="/ha-groups" help="ha-groups" intro="HA." />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  expect(
    await within(guide).findByRole("link", {
      name: /Turn on HA for a VM — cache \(Edit › General\)/,
    }),
  ).toHaveAttribute("href", "/vms/cache/edit");
  first.unmount();

  // HA가 켜진 VM이 하나라도 있으면 다 한 일이다(옛 `true`도, 정책 객체도)
  mockLists({ vm: [withId(vm("db", "running"), 1, true)] });
  const second = renderPage(<PageHeader nav="/ha-groups" help="ha-groups" intro="HA." />);
  const doneGuide = await screen.findByRole("region", { name: "About this page" });
  const doneRow = doneGuide.querySelector<HTMLElement>('[data-guide-step="haVm"]')!;
  await within(doneRow).findByText("Done");
  second.unmount();

  mockLists({ vm: [] });
  renderPage(<PageHeader nav="/ha-groups" help="ha-groups" intro="HA." />);
  const empty = await screen.findByRole("region", { name: "About this page" });
  const row = empty.querySelector<HTMLElement>('[data-guide-step="haVm"]')!;
  await within(row).findByText("Turn on HA for a VM");
  expect(within(row).queryByRole("link")).not.toBeInTheDocument();
  expect(row).toHaveTextContent("available after you create a VM");
});
