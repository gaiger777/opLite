// 통합 폴더 화면의 서버 읽기(계획 83 §8): 개수·내용·찾기·주체 찾기·폴더 감사·옮기기 미리 보기. 브라우저는 전체 VM 목록을
// 받지 않는다(설계 목표 6).
import { keepPreviousData, useInfiniteQuery, useQuery } from "@tanstack/react-query";

import { api, type ApiClient, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { MemberKind } from "@/auth/permissions";
import type { ItemKind } from "@/inventory/model";

/**
 * 폴더마다 직접 건 grant 수(트리의 방패·가운데 요약 줄). grant 목록은 `permission.modify`가 어디든 있는 사람만 읽는다. 키가
 * `permissions`로 시작해 권한을 바꾸면 다시 읽는다.
 */
export function useFolderGrantCounts(enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: ["permissions", "grants-on-folders"],
    queryFn: () => call(api.GET("/grants")),
    enabled,
    staleTime: 30_000,
    select: (r) => {
      const out = new Map<string, number>();
      for (const g of r.items) {
        if (g.spec.target.type === "folder") {
          out.set(g.spec.target.id, (out.get(g.spec.target.id) ?? 0) + 1);
        }
      }
      return out;
    },
  });
}

/**
 * 볼 수 있는 노드가 있는지(계획 101). 호스트 묶음은 폴더가 없어도 노드가 보이면 둔다 — 첫 호스트 폴더를 만들 자리다(서버
 * 개수가 노드를 세지 않으면 묶음이 늘 비어 보인다).
 */
export function useSeesNodes(): boolean {
  return (useList("node").data?.length ?? 0) > 0;
}

/** 이 화면의 질의 키 앞부분(옮기기·폴더 사건이 오면 다시 읽는다 — `live.ts` `REFRESH_ON`) */
export const INVENTORY_KEY = "inventory";

/** 폴더별 개수(서버가 5초 캐시). 0인 폴더는 빠진다 — 없으면 0이다. */
export function useFolderCounts(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: [INVENTORY_KEY, "counts"],
    queryFn: () => call(api.GET("/folders/counts")),
    select: (r) => r.items,
    refetchInterval: 15_000,
    enabled,
  });
}

export interface ContentsQuery {
  id: string;
  kinds: readonly ItemKind[] | null;
  deep: boolean;
  q: string;
}

/** 한 폴더의 하위 폴더와 자원(서버 페이지 100줄씩) */
export function useContents({ id, kinds, deep, q }: ContentsQuery, enabled = true) {
  const api = useApi();
  return useInfiniteQuery({
    queryKey: [INVENTORY_KEY, "contents", id, kinds?.join(",") ?? "", deep, q],
    queryFn: ({ pageParam }) =>
      call(
        api.GET("/folders/{id}/contents", {
          params: {
            path: { id },
            query: {
              ...(kinds && { kinds: kinds.join(",") }),
              ...(deep && { deep: true }),
              ...(q && { q }),
              limit: 100,
              ...(pageParam && { after: pageParam }),
            },
          },
        }),
      ),
    initialPageParam: "",
    getNextPageParam: (page) => page.next,
    placeholderData: keepPreviousData,
    enabled,
  });
}

/**
 * 자원 찾기(트리의 "자원:" 줄·자원 추가 대화상자). `movableTo`면 줄마다 옮길 수 있는지 서버가 판정한다. `topOnly`면 보는
 * 사람에게 트리 맨 위에 있는 것만(자원 추가의 "루트만" — 서버 `folder=root`, 볼 수 없는 폴더에 든 것 포함).
 */
export function useInventorySearch(
  q: string,
  {
    kinds,
    movableTo,
    topOnly = false,
    limit = 50,
  }: { kinds?: readonly string[]; movableTo?: string; topOnly?: boolean; limit?: number },
  enabled = true,
) {
  const api = useApi();
  return useQuery({
    queryKey: [INVENTORY_KEY, "search", q, kinds?.join(",") ?? "", movableTo ?? "", topOnly, limit],
    queryFn: () =>
      call(
        api.GET("/inventory/search", {
          params: {
            query: {
              ...(q && { q }),
              ...(kinds && kinds.length > 0 && { kinds: kinds.join(",") }),
              ...(movableTo && { movable_to: movableTo }),
              ...(topOnly && { folder: "root" }),
              limit,
            },
          },
        }),
      ),
    select: (r) => r.items,
    placeholderData: keepPreviousData,
    enabled,
  });
}

/** 권한을 줄 사용자·그룹 찾기(2자 이상 — 서버가 짧은 것은 400으로 막는다) */
export function usePrincipalSearch(q: string, enabled = true) {
  const api = useApi();
  const text = q.trim();
  return useQuery({
    queryKey: [INVENTORY_KEY, "principals", text],
    queryFn: () => call(api.GET("/principals", { params: { query: { q: text } } })),
    select: (r) => r.items,
    enabled: enabled && [...text].length >= 2,
    placeholderData: keepPreviousData,
    staleTime: 30_000,
  });
}

/** 폴더(와 하위)에 관한 감사 줄(루트 `cluster.admin`) */
export function useFolderAudit(folder: string, enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: [INVENTORY_KEY, "audit", folder],
    queryFn: () =>
      call(
        api.GET("/audit", {
          params: {
            query: {
              folder,
              deep: true,
              limit: 100,
              // 기본은 24시간이다. 폴더 기록은 더 길게(30일) 본다.
              since: String(Date.now() - 30 * 24 * 60 * 60 * 1000),
            },
          },
        }),
      ),
    enabled,
  });
}

export interface MoveRef {
  kind: MemberKind;
  key: string;
}

/** 옮기기 미리 보기(쓰지 않는다): 항목마다 결과, 할당량 전·후, 권한을 잃는 주체 */
export function previewMove(folder: string, items: readonly MoveRef[], client: ApiClient = api) {
  return call(
    client.POST("/folders/{id}/members", {
      params: { path: { id: folder }, query: { dry_run: true } },
      body: { items: [...items] },
    }),
  );
}

export type MovePreview = Awaited<ReturnType<typeof previewMove>>;

/** 미리 보기를 읽는다(고른 것이 바뀔 때마다) */
export function useMovePreview(folder: string | null, items: readonly MoveRef[]) {
  const key = items.map((i) => `${i.kind}/${i.key}`).join(",");
  const client = useApi();
  return useQuery({
    queryKey: [INVENTORY_KEY, "move-preview", folder, key],
    queryFn: () => previewMove(folder!, items, client),
    enabled: folder !== null && items.length > 0,
    placeholderData: keepPreviousData,
    staleTime: 0,
    gcTime: 0,
  });
}
