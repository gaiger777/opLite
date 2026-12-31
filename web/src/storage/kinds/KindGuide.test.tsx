// 계획 116: 풀 화면의 종류 안내 — 세 질문으로 추천, 종류마다 그림과 비교 표
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { PoolsPage } from "@/storage/PoolsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, pool } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";

it("recommends a storage type from three questions and compares the types", async () => {
  mockLists({ node: [NODE], "storage-pool": [pool("local")] });
  const user = userEvent.setup();
  const { container } = renderPage(<PoolsPage />, {
    path: "/storage-pools",
    url: "/storage-pools?tab=guide",
  });
  const views = await screen.findByRole("navigation", { name: "Views of this page" });
  expect(
    within(views)
      .getAllByRole("link")
      .map((l) => l.textContent),
  ).toEqual(["Pools", "Balance", "Types guide"]);
  // 기본 답(노드 2대 · 공유 장치 없음 · HA) → 공유 장치가 있어야 한다
  expect(await screen.findByText(/HA with 2 nodes needs shared storage hardware/)).toBeVisible();
  await user.click(screen.getByRole("radio", { name: "3 or more" }));
  expect(screen.getByText(/build Ceph from the node disks/)).toBeVisible();
  expect(screen.getByRole("link", { name: "Create a pool of this type" })).toHaveAttribute(
    "href",
    "/storage-pools?create=1&preset=kind:rbd",
  );
  const table = screen.getByRole("table", { name: "Compare types" });
  expect(within(table).getAllByRole("img")).toHaveLength(7);
  expect(within(table).getByRole("row", { name: /Snapshots/ })).toHaveTextContent(
    "qcow2 disks only",
  );
  await expectNoAxeViolations(container);
  // 작은 그림은 눌러서 크게 본다(사용자 2027-01-01).
  await user.click(within(table).getByRole("button", { name: "Enlarge: NFS" }));
  const large = await screen.findByRole("dialog", { name: "NFS" });
  expect(within(large).getByRole("img")).toHaveAccessibleName(/NFS server/);
  await expectNoAxeViolations(large);
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
});
