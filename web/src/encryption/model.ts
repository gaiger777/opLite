// 디스크 암호화(계획 103)의 질의와 순수 도움 함수: 키 공급자 목록, 기능 문, 암호화 여부, 노드마다 KEK 준비. 첫 화면 묶음에
// 들어가는 작은 모듈이다(자물쇠 칩·VM 메뉴·노드 줄이 쓴다) — 키 공급자 화면은 `KeyProvidersPage`(늦게 받음).
import { type QueryClient, useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { clusterHas } from "@/storage/san";

type Schemas = components["schemas"];
export type KeyProvider = Schemas["Resource_KeyProviderSpec_KeyProviderStatus"];
export type KmipConfig = Schemas["KmipConfig"];
export type CreateKeyProviderRequest = Schemas["CreateKeyProviderRequest"];

/** 서버 `node::DISK_ENCRYPTION` — 모든 노드가 알 때만 공급자·암호화 볼륨·`vm encrypt`를 받는다 */
export const DISK_ENCRYPTION = "disk-encryption";

export const KEY_PROVIDERS_KEY = ["key-providers"] as const;

/** `GET /key-providers`(루트 `cluster.read` — KMIP 클라이언트 키는 뺀 보기) */
export function useKeyProviders(enabled = true) {
  return useQuery({
    queryKey: KEY_PROVIDERS_KEY,
    queryFn: () => call(api.GET("/key-providers")),
    select: (list) => list.items,
    enabled,
  });
}

export async function refreshKeyProviders(queryClient: QueryClient) {
  await queryClient.invalidateQueries({ queryKey: KEY_PROVIDERS_KEY });
}

/**
 * 만들기·회전 답(`KeyProviderWithRecovery`)의 공급자. 생성된 타입은 utoipa 제네릭 탓에 엉뚱한 스펙(`GrantSpec`)을 적으므로
 * 여기서 바로잡는다.
 */
export function providerOf(out: Schemas["KeyProviderWithRecovery"]): KeyProvider {
  return out.provider as unknown as KeyProvider;
}

/** 모든 노드가 디스크 암호화를 안다 */
export function encryptionReady(nodes: readonly Node[] | null | undefined): boolean {
  return clusterHas(nodes, DISK_ENCRYPTION);
}

/** 볼륨·VM이 암호화됐다(스펙에 `encryption`이 있다) */
export function isEncrypted(item: { spec: { encryption?: unknown } }): boolean {
  return item.spec.encryption != null;
}

/** 공급자 이름(스펙의 `encryption.provider`, 모르면 빈 글) */
export function encryptionProvider(item: {
  spec: { encryption?: { provider?: string } | null };
}): string {
  return item.spec.encryption?.provider ?? "";
}

export function providerKind(p: KeyProvider): "builtin" | "kmip" {
  return "kmip" in p.spec.kind ? "kmip" : "builtin";
}

/** KMIP 설정(kmip 공급자만) */
export function kmipConfig(p: KeyProvider): KmipConfig | undefined {
  return "kmip" in p.spec.kind ? p.spec.kind.kmip : undefined;
}

/** 기본 공급자(없으면 첫 것) */
export function defaultProvider(list: readonly KeyProvider[]): KeyProvider | undefined {
  return list.find((p) => p.spec.default) ?? list[0];
}

/** KEK id의 짧은 꼴(`kek-0123456789ab…`) */
export function shortKek(id: string): string {
  return id.length > 16 ? `${id.slice(0, 16)}…` : id;
}

/**
 * 공급자 하나의 노드마다 준비: 지금 KEK를 가진 노드와 못 가진 노드(까닭 — `crypto.provider_errors`). 위트니스는 VM을 돌리지
 * 않아 뺀다.
 */
export function readiness(
  p: KeyProvider,
  nodes: readonly Node[],
): { ready: Node[]; missing: { node: Node; error?: string }[] } {
  const ready: Node[] = [];
  const missing: { node: Node; error?: string }[] = [];
  for (const node of nodes) {
    if (node.spec.witness) {
      continue;
    }
    if (node.status.crypto?.ready_keks?.includes(p.spec.kek_id)) {
      ready.push(node);
    } else {
      const error = node.status.crypto?.provider_errors?.find((e) => e.provider === p.name)?.error;
      missing.push(error === undefined ? { node } : { node, error });
    }
  }
  return { ready, missing };
}
