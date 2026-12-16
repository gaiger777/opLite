import { screen, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import type { Principal } from "@/api/types";
import { BackupJobsPage } from "@/backups/BackupJobsPage";
import { ImagesPage } from "@/images/ImagesPage";
import { type CreateParams, useCreateParam } from "@/lib/createParam";
import { NetworksPage } from "@/networks/NetworksPage";
import { PoolsPage } from "@/storage/PoolsPage";
import { pool } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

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
  const { router } = renderPage(<ImagesPage />, {
    path: "/images",
    url: "/images?tab=iso&create=1&x=1",
  });
  expect(await screen.findByRole("form", { name: "Add an ISO image" })).toBeInTheDocument();
  expect(router.state.location.search).toBe("?tab=iso&x=1");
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

// 권한(`/permissions/mine`)을 읽기 전에는 전역 역할로 보므로, 역할로는 못 해도 grant로 할 수 있는 사람의 `?create=1`을 버리지
// 않고 권한을 다 읽을 때까지 기다린다.
it("waits for the user's permissions before it decides", async () => {
  let release: () => void = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  server.use(
    http.get(apiUrl("/permissions/mine"), async () => {
      await gate;
      return HttpResponse.json({
        all: false,
        root: ["system.read", "cluster.read", "cluster.admin"],
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      });
    }),
  );
  const { router } = renderPage(<PoolsPage />, {
    path: "/storage-pools",
    url: "/storage-pools?create=1",
    as: VIEWER,
  });
  // 목록은 이미 읽었다(화면이 열 준비가 됨) — 권한만 아직이다.
  expect(await screen.findByText("backup")).toBeInTheDocument();
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(router.state.location.search).toBe("?create=1");
  release();
  expect(await screen.findByRole("dialog", { name: "Create a storage pool" })).toBeInTheDocument();
  expect(router.state.location.search).toBe("");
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
