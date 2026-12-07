import { screen, waitFor } from "@testing-library/react";

import type { Principal } from "@/api/types";
import { BackupJobsPage } from "@/backups/BackupJobsPage";
import { IsosPage } from "@/isos/IsosPage";
import { type CreateParams, useCreateParam } from "@/lib/createParam";
import { NetworksPage } from "@/networks/NetworksPage";
import { PoolsPage } from "@/storage/PoolsPage";
import { pool } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";

const VIEWER: Principal = {
  user: "00000000-0000-0000-0000-000000000003",
  name: "viewer",
  role: "viewer",
};

beforeEach(() => mockLists({ "storage-pool": [pool("backup", { backups: true })] }));

it.each([
  ["/storage-pools", <PoolsPage />, "Create a storage pool"],
  ["/networks", <NetworksPage />, "Create a network"],
  ["/backup-jobs", <BackupJobsPage />, "Create backup schedule"],
])(
  "opens the create dialog of %s from ?create=1 and drops the query",
  async (path, page, title) => {
    const { router } = renderPage(page, { path, url: `${path}?create=1&x=1` });
    expect(await screen.findByRole("dialog", { name: title })).toBeInTheDocument();
    expect(router.state.location.search).toBe("?x=1");
  },
);

// 만들기 개편 CX-3: ISO는 목록 위 제자리 빠른 카드(올리기·받기 한 카드)
it("opens the ISO card from ?create=1 and drops the query", async () => {
  const { router } = renderPage(<IsosPage />, { path: "/isos", url: "/isos?create=1&x=1" });
  expect(await screen.findByRole("form", { name: "Add an ISO image" })).toBeInTheDocument();
  expect(router.state.location.search).toBe("?x=1");
});

it("does not open it for a role that cannot create", async () => {
  const { router } = renderPage(<PoolsPage />, {
    path: "/storage-pools",
    url: "/storage-pools?create=1",
    as: VIEWER,
  });
  await waitFor(() => expect(router.state.location.search).toBe(""));
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

describe("the extra create queries", () => {
  function Probe({ allowed = true, onOpen }: { allowed?: boolean; onOpen(p: CreateParams): void }) {
    useCreateParam(onOpen, allowed);
    return <p>page</p>;
  }

  it("hands preset, from, draft and panel to the flow and drops all five", async () => {
    const onOpen = vi.fn();
    const { router } = renderPage(<Probe onOpen={onOpen} />, {
      path: "/networks",
      url: "/networks?create=1&preset=private&from=web&draft=d1&panel=subnets&x=1",
    });
    await waitFor(() => expect(onOpen).toHaveBeenCalledTimes(1));
    expect(onOpen).toHaveBeenCalledWith({
      preset: "private",
      from: "web",
      draft: "d1",
      panel: "subnets",
    });
    await waitFor(() => expect(router.state.location.search).toBe("?x=1"));
    // 뒤로 가기·다시 그리기가 다시 열지 않는다
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("opens with no extras as before and leaves the extras alone without create=1", async () => {
    const onOpen = vi.fn();
    const { router, unmount } = renderPage(<Probe onOpen={onOpen} />, {
      path: "/networks",
      url: "/networks?create=1",
    });
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith({}));
    expect(router.state.location.search).toBe("");
    unmount();
    const other = vi.fn();
    const second = renderPage(<Probe onOpen={other} />, {
      path: "/networks",
      url: "/networks?preset=private",
    });
    await screen.findByText("page");
    expect(other).not.toHaveBeenCalled();
    expect(second.router.state.location.search).toBe("?preset=private");
  });

  it("drops the queries but does not open without the right", async () => {
    const onOpen = vi.fn();
    const { router } = renderPage(<Probe allowed={false} onOpen={onOpen} />, {
      path: "/networks",
      url: "/networks?create=1&draft=d1&panel=subnets",
    });
    await waitFor(() => expect(router.state.location.search).toBe(""));
    expect(onOpen).not.toHaveBeenCalled();
  });
});
