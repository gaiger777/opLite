// 계획 116: "이 화면" 안내 — 모든 메뉴 화면에 문구가 있고, 처음 할 일은 실제 상태로 체크되며, 접으면 기억한다
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { PageHeader } from "@/components/PageHeader";
import { guideId } from "@/guide/steps";
import i18n from "@/i18n";
import { GROUPS } from "@/layout/nav";
import { pool, volume } from "@/test/fixtures";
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
  await within(pool_).findByText("(done)");
  expect(within(guide).getByRole("link", { name: "Create a data disk" })).toHaveAttribute(
    "href",
    "/volumes?create=1",
  );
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
});

it("shows the backup step on the backups page as plain text, not a link back to the same page", async () => {
  mockLists({ backup: [] });
  renderPage(<PageHeader nav="/backups" help="backups" intro="Backups." />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  const row = guide.querySelector<HTMLElement>('[data-guide-step="backup"]')!;
  await within(row).findByText("Check the first backup");
  expect(within(row).queryByRole("link")).not.toBeInTheDocument();
});
