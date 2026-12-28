import { useQuery } from "@tanstack/react-query";
import { useCallback, useMemo } from "react";

import { api, type ApiClient, call, useApi, useApiScope } from "@/api/client";
import { useOptionalPrincipal, usePrincipal } from "@/auth/AuthProvider";
import type { Vm } from "@/api/types";
import { objectTarget, Permissions, type Privilege } from "@/auth/permissions";

/** 내 권한의 캐시 키. 실시간 연결이 열 때마다 다시 읽는다(`LiveProvider`). */
export const PERMISSIONS_KEY = ["permissions", "mine"] as const;

export function fetchPermissions(client: ApiClient = api, signal?: AbortSignal) {
  return call(client.GET("/permissions/mine", { signal }));
}

/**
 * 원격 범위(계획 90-4)에서 볼 역할: 중계 쓰기는 이 클러스터의 admin만 하므로 admin이 아니면 읽기만(viewer) — 원격 권한을
 * 묻지 않는다. admin이면 원격의 `/permissions/mine`(토큰 주인의 권한)을 받기 전까지 viewer다.
 */
export function scopedRole<R extends string>(role: R, remote: string | null): R | "viewer" {
  return remote === null ? role : "viewer";
}

/**
 * 내 권한(`GET /permissions/mine`, 설계 §13 웹 "숨기기"). 받기 전이나 받지 못하면 전역 역할의 권한이다. 권한이
 * 바뀌면 서버가 watch를 `permissions`로 닫고, 다시 연결하며 새로 읽는다. 로그인 밖(시험의 단독 화면)에서는
 * admin처럼 모두 보인다.
 */
export function usePermissions(): Permissions {
  const { me, mine, remote } = useMine();
  const role = scopedRole(me?.role ?? "admin", remote);
  return useMemo(
    () => (mine.data ? new Permissions(mine.data) : Permissions.fromRole(role)),
    [mine.data, role],
  );
}

function useMine() {
  const me = useOptionalPrincipal();
  const client = useApi();
  const remote = useApiScope();
  const mine = useQuery({
    queryKey: PERMISSIONS_KEY,
    queryFn: () => fetchPermissions(client),
    staleTime: Infinity,
    retry: false,
    enabled: me !== null && (remote === null || me.role === "admin"),
  });
  return { me, mine, remote };
}

/**
 * 내 권한을 한 번이라도 받았거나 받지 못했는지(그 전의 `usePermissions()`는 전역 역할로 본 값이다). 권한으로 기본값을
 * 정하는 화면(새 VM의 폴더)과 "권한 없음" 안내가 기다린다.
 */
export function usePermissionsReady(): boolean {
  const { me, mine, remote } = useMine();
  return me === null || mine.isFetched || (remote !== null && me.role !== "admin");
}

/** 탭 보이기·마지막 탭 기억에 쓰는 사용자와 권한(`nav.ts`의 `NavUser`) */
export function useNavUser(): { user: string; gate: Permissions } {
  const me = usePrincipal();
  const gate = usePermissions();
  return useMemo(() => ({ user: me.user, gate }), [me.user, gate]);
}

/** VM 하나의 권한 묻기(그 VM의 폴더·객체 grant까지). VM이 아직 없으면 거짓이다. */
export function useVmCan(vm: Vm | null | undefined): (privilege: Privilege) => boolean {
  const perms = usePermissions();
  return useCallback(
    (privilege: Privilege) =>
      !!vm &&
      // 부하 분산기의 프록시 VM(계획 178-2)은 서버가 옮기기 말고는 모두 거절한다(409 `managed_vm`).
      (!vm.spec.appliance || privilege === "vm.migrate") &&
      perms.has(privilege, objectTarget("vm", vm)),
    [perms, vm],
  );
}
