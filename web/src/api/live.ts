import { useQuery } from "@tanstack/react-query";

import { ApiError, api, type ApiClient, call, useApi } from "@/api/client";
import type { Resources, WatchKind } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import type { MetricsMessage } from "@/api/metricsStream";

/** 화면이 실시간으로 보는 리소스 종류. 사용자와 토큰은 감시할 수 없다. */
export const KINDS: WatchKind[] = [
  "vm",
  "volume",
  "storage-pool",
  "node",
  "task",
  "network",
  "snapshot",
  "security-group",
  "backup",
  "backup-job",
  "vm-import",
  "ha-group",
  "placement-rule",
  "folder",
];

/**
 * 서버가 상태를 덧붙인 보기 목록이라 watch로는 사건만 받고 그 화면의 질의를 다시 읽는 종류(계획 67): 라우터(게이트웨이
 * 순위)·유동 IP(상태)·부하 분산기(멤버 건강)·네트워크 옮기기. 모두 폴더를 따라 서버가 사건마다 거른다.
 */
export const VIEW_KINDS = [
  "router",
  "floating-ip",
  "load-balancer",
  "network-migration",
  // 올린 TLS 인증서(계획 178-3): 개인 키를 뺀 보기
  "tls-certificate",
  // 백업 저장소(계획 68): 비밀을 뺀 보기라 사건이 오면 목록을 다시 읽는다.
  "backup-store",
  // VMware 이전(계획 72): 원본 연결은 비밀번호를 뺀 보기, 계획·항목은 화면이 계획마다 따로 읽는다.
  "vmware-source",
  "vmware-migration",
  "vmware-vm",
  // 계획 73: 적용 묶음(드리프트는 리더가 status에 쓴다)과 ACME 셋(비밀을 뺀 보기)
  "apply-set",
  "acme-account",
  "acme-dns",
  "certificate",
  // 계획 76: 복구 계획(보호 상태는 리더가 status에 쓴다)과 DR 실행(엔진이 진행을 쓴다)
  "recovery-plan",
  "dr-run",
  // 계획 196: 연속 복제(에이전트가 회차마다 status에 쓴다)
  "vm-replica",
  // 계획 107: 네트워크 영역(노드 준비·네트워크 수는 서버가 셈한 보기)
  "network-zone",
  // 계획 108: 복구 시험(스케줄러가 시도의 진행을 status에 쓴다)
  "recovery-check",
  "recovery-proof",
  // 계획 118: 클러스터 업그레이드(리더 관리자가 노드마다 단계를 status에 쓴다)
  "cluster-upgrade",
] as const;
export type ViewKind = (typeof VIEW_KINDS)[number];

/** 통합 폴더 화면(계획 83)의 개수·내용: 자원·폴더가 생기거나 옮겨지면 다시 읽는다(서버 개수는 5초 캐시). */
const INVENTORY = [
  ["inventory", "counts"],
  ["inventory", "contents"],
] as const;

/**
 * 사건이 오면 다시 읽을 질의 키(앞부분). 라우터·유동 IP·부하 분산기는 서로의 상태와 네트워크 주소 표·토폴로지를 바꾼다.
 * 네트워크·VM 사건은 토폴로지·유동 IP 상태·옮기기 진행을 바꾼다.
 */
export const REFRESH_ON: Partial<Record<ViewKind | WatchKind, readonly (readonly string[])[]>> = {
  router: [
    ["routers"],
    ["floating-ips"],
    ["load-balancers"],
    ["network-ips"],
    ["network-topology"],
    ...INVENTORY,
  ],
  "floating-ip": [["floating-ips"], ["network-ips"], ["network-topology"], ...INVENTORY],
  "load-balancer": [["load-balancers"], ["network-ips"], ["network-topology"], ...INVENTORY],
  "network-migration": [["network-migrations"], ["network-topology"]],
  // 부하 분산기의 보기가 붙은 인증서의 이름과 끝나는 때를 담는다.
  "tls-certificate": [["tls-certificates"], ["load-balancers"]],
  "backup-store": [["backup-stores"]],
  "vmware-source": [["vmware-sources"]],
  "vmware-migration": [["vmware-migrations"]],
  "vmware-vm": [["vmware-vms"]],
  "apply-set": [["apply-sets"]],
  "acme-account": [["acme-accounts"]],
  "acme-dns": [["acme-dns"]],
  certificate: [["certificates"], ["load-balancers"]],
  // 실행이 바뀌면 계획의 지금 실행·마지막 시험과 보고도 바뀐다.
  "recovery-plan": [["dr-plans"]],
  "dr-run": [["dr-runs"], ["dr-plans"]],
  "vm-replica": [["dr-replicas"]],
  // VM 내보내기(계획 72)는 watch 종류가 아니다 — 내보내기·지우기 Task가 바뀌면 목록을 다시 읽는다.
  // 업데이트 묶음의 "준비 중"은 준비 Task에서 온다(계획 152).
  task: [["vm-exports"], ["update-bundles"]],
  // 영역 보기의 네트워크 수는 네트워크에서 셈한다(계획 107). 노드 준비는 노드 사건마다 다시 읽지 않는다(잦다).
  "network-zone": [["network-zones"]],
  // 계획 108: 복구 시험 목록(백업의 부팅 결과 `boot_check`는 백업 사건으로 따로 온다)
  "recovery-check": [["recovery-checks"]],
  // 계획 202: 일정의 상태가 바뀌면 VM별 결과와 보고서 목록도 바뀐다
  "recovery-proof": [["recovery-proofs"]],
  "cluster-upgrade": [["cluster-upgrades"]],
  network: [["network-topology"], ["load-balancers"], ["network-zones"], ...INVENTORY],
  vm: [["network-topology"], ["floating-ips"], ...INVENTORY],
  "storage-pool": INVENTORY,
  folder: INVENTORY,
};

/** 다시 읽기를 모으는 시간(사건이 몰려도 한 번 — 설계 §12.3 "1초 모아") */
export const REFRESH_BATCH_MS = 1000;

/**
 * 목록 없이 watch로만 받는 클러스터 설정(`Settings`, 늘 하나). 캐시 키는 `SETTINGS_KEY`이고, 연결할 때마다
 * `LiveProvider`가 다시 읽는다.
 */
export const SETTINGS_KIND = "settings";
export const SETTINGS_KEY = ["settings"] as const;
/** 구독 상태(`GET /subscription`). 키는 설정에 있으므로 설정이 바뀌거나 다시 연결하면 다시 읽는다. */
export const SUBSCRIPTION_KEY = ["subscription"] as const;
/**
 * 라이선스 상태(`GET /license`, 계획 119). 구독 키 밑에 두어 구독 상태를 다시 읽을 때(설정 변경·노드 합류·다시 연결) 함께
 * 다시 읽는다.
 */
export const LICENSE_KEY = ["subscription", "license"] as const;
/** 구독 상태를 다시 읽는 주기(만료는 시각으로 정해진다) */
export const SUBSCRIPTION_REFRESH_MS = 60 * 60 * 1000;

/** 목록 응답. `revision`은 목록을 읽은 시점의 클러스터 revision이다. */
export interface List<T> {
  revision: number;
  items: T[];
}

interface Versioned {
  id: string;
  revision: number;
}

export type WatchEvent =
  | { type: "put"; kind: WatchKind | ViewKind | typeof SETTINGS_KIND; resource: Versioned }
  | {
      type: "deleted";
      revision: number;
      kind: WatchKind | ViewKind | typeof SETTINGS_KIND;
      resource: Versioned;
    }
  | { type: "reset"; revision: number }
  | { type: "error"; code: string; message?: string }
  | { type: "heartbeat" }
  | MetricsMessage;

export function listKey(kind: WatchKind) {
  return ["list", kind] as const;
}

export async function fetchList<K extends WatchKind>(
  kind: K,
  client: ApiClient = api,
  signal?: AbortSignal,
): Promise<List<Resources[K]>> {
  const init = { signal };
  const list = await (() => {
    switch (kind) {
      case "vm":
        return call(client.GET("/vms", init));
      case "volume":
        return call(client.GET("/volumes", init));
      case "storage-pool":
        return call(client.GET("/storage-pools", init));
      case "node":
        return call(client.GET("/nodes", init));
      case "task":
        return call(client.GET("/tasks", init));
      case "network":
        return call(client.GET("/networks", init));
      case "snapshot":
        return call(client.GET("/snapshots", init));
      case "security-group":
        return call(client.GET("/security-groups", init));
      case "backup":
        return call(client.GET("/backups", init));
      case "backup-job":
        return call(client.GET("/backup-jobs", init));
      case "vm-import":
        return call(client.GET("/vm-imports", init));
      case "ha-group":
        return call(client.GET("/ha-groups", init));
      case "placement-rule":
        return call(client.GET("/placement-rules", init));
      case "folder":
        return call(client.GET("/folders", init));
    }
  })();
  return list as List<Resources[K]>;
}

/**
 * 목록에 이벤트 하나를 반영한다. 리소스의 revision이 목록에 있는 것보다 클 때만 적용하므로, 목록을 읽은
 * 시점보다 오래된 이벤트가 다시 와도 결과가 같다.
 */
export function applyEvent<T extends Versioned>(list: List<T>, event: WatchEvent): List<T> {
  if (event.type !== "put" && event.type !== "deleted") {
    return list;
  }
  const at = list.items.findIndex((item) => item.id === event.resource.id);
  const current = at >= 0 ? list.items[at] : undefined;
  if (event.type === "put") {
    if (current && current.revision >= event.resource.revision) {
      return list;
    }
    const items = [...list.items];
    if (at >= 0) {
      items[at] = event.resource as T;
    } else {
      items.push(event.resource as T);
    }
    return { ...list, items };
  }
  if (!current || current.revision >= event.revision) {
    return list;
  }
  return { ...list, items: list.items.filter((item) => item.id !== event.resource.id) };
}

/**
 * 리소스 목록. 처음에는 직접 읽고, 그 뒤로는 watch가 바꾼다(`LiveProvider`). 루트에서 읽어야 하는 종류를 읽을 수
 * 없으면(폴더 사용자) 묻지 않는다(`data`가 없다). 노드는 위임받은 것만 받는다(계획 101 — `Permissions.lists`).
 */
export function useList<K extends WatchKind>(kind: K) {
  const readable = usePermissions().lists(kind);
  const client = useApi();
  return useQuery({
    queryKey: listKey(kind),
    queryFn: () => fetchList(kind, client),
    staleTime: Infinity,
    select: (list) => list.items,
    enabled: readable,
  });
}

/**
 * 클러스터 설정. 아직 저장한 적이 없으면 서버가 기본값(revision 0)을 돌려준다. 루트 `cluster.read`가 없으면 묻지
 * 않는다(403이고, 권한을 잃으면 `LiveProvider`가 옛 값을 버린다).
 */
export function useSettings() {
  const readable = usePermissions().reads("settings");
  const client = useApi();
  return useQuery({
    queryKey: SETTINGS_KEY,
    queryFn: () => call(client.GET("/settings")),
    staleTime: Infinity,
    enabled: readable,
  });
}

/** 구독 상태. 노드 수와 시각으로 서버가 계산한다. 시각에 따라 만료되므로 한 시간마다 다시 읽는다. */
export function useSubscription() {
  const readable = usePermissions().reads("settings");
  const client = useApi();
  return useQuery({
    queryKey: SUBSCRIPTION_KEY,
    queryFn: () => call(client.GET("/subscription")),
    staleTime: Infinity,
    refetchInterval: SUBSCRIPTION_REFRESH_MS,
    enabled: readable,
  });
}

/** 라이선스 상태(키 목록·사용/권리·유예). 구독 상태와 같이 한 시간마다 다시 읽는다. */
export function useLicense() {
  const readable = usePermissions().reads("settings");
  const client = useApi();
  return useQuery({
    queryKey: LICENSE_KEY,
    queryFn: () => call(client.GET("/license")),
    staleTime: Infinity,
    refetchInterval: SUBSCRIPTION_REFRESH_MS,
    enabled: readable,
  });
}

export const CLUSTER_KEY = ["cluster"] as const;
/** `/cluster`(멤버·리더)는 watch가 없다 — 클러스터 화면과 같은 간격으로 다시 읽는다 */
export const CLUSTER_REFRESH_MS = 10_000;

/**
 * 클러스터 이름·멤버·리더(`GET /cluster`). 홈(머리·상태 띠)과 인프라 맵이 같은 질의를 쓴다. 403(클러스터 읽기 없음)은 다시 묻지
 * 않고 그 밖의 실패는 한 번만 다시 묻는다(다음 주기에 또 묻는다).
 */
export function useCluster(enabled = true) {
  const client = useApi();
  return useQuery({
    queryKey: CLUSTER_KEY,
    queryFn: () => call(client.GET("/cluster")),
    refetchInterval: CLUSTER_REFRESH_MS,
    retry: (count, error) => !(error instanceof ApiError && error.status === 403) && count < 1,
    enabled,
  });
}
