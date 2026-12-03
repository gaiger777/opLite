// 계획 85-6: 만들기·고치기가 옆 서랍(B)인 화면들 — 열면 서랍이고, 단추 줄은 스크롤하는 본문 밖(칸을 덮지 않는다), 구획 제목이
// 있고(구획이 있는 폼), axe 위반이 없다.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { BackupJobsPage } from "@/backups/BackupJobsPage";
import { HaChecksPage } from "@/ha-checks/HaChecksPage";
import { HaGroupsPage } from "@/ha-groups/HaGroupsPage";
import { NotificationTargetsPage } from "@/alerts/NotificationTargetsPage";
import { PlacementRulesPage } from "@/placement/PlacementRulesPage";
import { PoolsPage } from "@/storage/PoolsPage";
import { NODE, pool } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const CASES: [string, () => React.ReactElement, string, string[], { path?: string }?][] = [
  [
    "Create a storage pool",
    () => <PoolsPage />,
    "Create a storage pool",
    ["Basics", "Connection details", "Nodes"],
  ],
  [
    "Create backup schedule",
    () => <BackupJobsPage />,
    "Create backup schedule",
    ["Basics", "Retention and copies"],
  ],
  ["Create HA group", () => <HaGroupsPage />, "Create HA group", []],
  ["Create HA check", () => <HaChecksPage />, "Create HA check", []],
  ["Create placement rule", () => <PlacementRulesPage />, "Create placement rule", []],
  [
    "Create notification target",
    () => <NotificationTargetsPage />,
    "Create notification target",
    [],
    { path: "/settings/notifications" },
  ],
];

it.each(CASES)(
  "opens %s in a side sheet with the buttons below the body",
  async (button, page, title, sections, at) => {
    mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true }), pool("shared")] });
    server.use(
      http.get(apiUrl("/notification-targets"), () =>
        HttpResponse.json({ revision: 1, items: [] }),
      ),
      http.get(apiUrl("/ha-checks"), () => HttpResponse.json({ revision: 1, items: [] })),
    );
    const user = userEvent.setup();
    const { container } = renderPage(page(), at);
    // 목록을 읽기 전에는 막혀 있다(HA 검사)
    await waitFor(async () =>
      expect((await screen.findAllByRole("button", { name: button }))[0]).toBeEnabled(),
    );
    await user.click(screen.getAllByRole("button", { name: button })[0]!);
    const sheet = await screen.findByRole("dialog", { name: title });
    expect(sheet).toHaveAttribute("data-slot", "create-sheet");
    const body = sheet.querySelector("[data-slot=create-sheet-body]")!;
    const footer = sheet.querySelector<HTMLElement>("[data-slot=create-sheet-footer]")!;
    expect(body.contains(footer)).toBe(false);
    expect(within(footer).getByRole("button", { name: "Cancel" })).toBeVisible();
    for (const name of sections) {
      expect(within(sheet).getByRole("region", { name })).toBeVisible();
    }
    await expectNoAxeViolations(container, { disable: ["region"] });
  },
);
