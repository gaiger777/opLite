// VM 목록의 사용(실시간) 값(계획 80-6, 설계 §4): 지금 쪽에 보이는 도는 VM만 `GET /metrics/vms?vms=…`로 5초마다 묻고 새 점을
// 잇는다(240개 중 한 쪽 50개 — 화면 밖 쪽은 묻지 않는다). 사용 열로 정렬하면 1분마다 서버 순위(`sort=…&limit=100`)의
// 차례로 줄 세운다(5초마다 줄이 뛰지 않게). 보이지 않는 탭에서는 react-query가 폴링을 멈춘다.
import { useQuery } from "@tanstack/react-query";
import { useRef } from "react";

import { api, type ApiClient, call, useApi } from "@/api/client";
import {
  LIVE_MS,
  mergeSamples,
  minLast,
  RERANK_MS,
  type VmSort,
  type VmUsage,
} from "@/dashboard/usage";

/** 목록 미니 차트의 기간(처음 묻는 점도 이만큼만 — 쪽을 넘길 때 받는 양을 줄인다) */
export const LIST_WINDOW_MS = 5 * 60 * 1000;
/** 서버가 한 번에 주는 VM 수의 상한(`limit` 1~100) */
const MAX_VMS = 100;

/** 사용 열 id ↔ 서버 정렬 */
export const USAGE_SORT: Record<string, VmSort> = {
  use_cpu: "cpu",
  use_mem: "memory",
  use_io: "disk_io",
  use_net: "network",
};

/**
 * 이 VM들의 새 점을 묻고 `acc`에 잇는다. 처음 보는 VM은 따로 최근 `LIST_WINDOW_MS`부터(브라우저 시계 — 노드 시계와 몇 초
 * 어긋나도 점이 조금 더하거나 덜할 뿐) 묻고, 이미 물은 VM은 지난번에 읽힌(`ok`) VM의 가장 이른 마지막 시각 뒤만 묻는다.
 * 점 없는 VM(옛 노드·닿지 않는 노드·막 켜짐) 하나 때문에 쪽 전체의 5분 치를 다시 받지 않는다(리뷰 C1).
 */
export async function fetchListUsage(
  ids: readonly string[],
  acc: Map<string, VmUsage>,
  now = Date.now(),
  client: ApiClient = api,
): Promise<Map<string, VmUsage>> {
  const wanted = ids.slice(0, MAX_VMS);
  // 처음 보거나, 마지막 점이 창보다 오래된(껐다 켠) VM은 따로 창부터 묻는다 — 옛 점이 `since`를 끌어내리지 않게(리뷰 2 작음 1)
  const stale = (id: string) => {
    const v = acc.get(id);
    const last = v?.samples.at(-1)?.t;
    return !v || (v.usage === "ok" && last !== undefined && last < now - LIST_WINDOW_MS);
  };
  const fresh = wanted.filter(stale);
  const seen = wanted.filter((id) => !stale(id));
  const read = seen.flatMap((id) => {
    const v = acc.get(id)!;
    return v.usage === "ok" ? [v.samples] : [];
  });
  const ask = async (vms: string[], since: number | undefined) => {
    if (vms.length === 0) return [];
    const res = await call(
      client.GET("/metrics/vms", {
        params: {
          query: {
            vms: vms.join(","),
            limit: vms.length,
            ...(since === undefined ? {} : { since }),
          },
        },
      }),
    );
    return res.vms;
  };
  const replies = await Promise.all([ask(seen, minLast(read)), ask(fresh, now - LIST_WINDOW_MS)]);
  for (const v of replies.flat()) {
    acc.set(v.vm, {
      ...v,
      samples: mergeSamples(acc.get(v.vm)?.samples ?? [], v.samples, LIST_WINDOW_MS),
    });
  }
  return new Map(acc);
}

/** 지금 쪽의 도는 VM(`ids`)의 사용. VM id → 줄 */
export function useListUsage(ids: readonly string[], enabled: boolean) {
  const client = useApi();
  const acc = useRef(new Map<string, VmUsage>());
  const key = [...ids].sort().join(",");
  return useQuery({
    queryKey: ["vms", "list-usage", key],
    queryFn: () => fetchListUsage(ids, acc.current, undefined, client),
    refetchInterval: LIVE_MS,
    refetchIntervalInBackground: false,
    // 쪽이 바뀌어도 앞 값을 보인다(새 쪽 줄은 첫 답까지 비어 있다).
    placeholderData: (prev) => prev,
    enabled: enabled && ids.length > 0,
  });
}

/**
 * 사용 열 정렬: 서버 순위(큰 값부터, 값 없는 VM은 뒤)의 VM id → 정렬 값(앞일수록 큼). 서버는 `since`와 상관없이 VM마다
 * 가장 최근 점으로 순위를 매기므로(리뷰 C2) 브라우저와 노드 시계가 어긋나도 순위는 맞다. 순위 밖 VM은 없다(맨 뒤 — 서버
 * 순위는 상위 100개뿐이라 도는 VM이 100개를 넘으면 그 뒤는 원래 차례다). 점은 쓰지 않으므로 최근 30초만 받는다.
 */
export function useUsageRank(sort: VmSort | undefined, enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: ["vms", "usage-rank", sort],
    queryFn: async () => {
      const res = await call(
        api.GET("/metrics/vms", {
          params: { query: { sort, limit: MAX_VMS, since: Date.now() - 30_000 } },
        }),
      );
      return new Map(res.vms.map((v, i) => [v.vm, res.vms.length - i]));
    },
    refetchInterval: RERANK_MS,
    refetchIntervalInBackground: false,
    enabled: enabled && sort !== undefined,
  });
}
