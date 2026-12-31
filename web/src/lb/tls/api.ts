// 올린 TLS 인증서(계획 178-3 §8.1)의 질의와 부하 분산기 작성기가 고를 인증서. 목록에는 개인 키가 없고 watch 사건이 오면 다시
// 읽는다(`LiveProvider`의 `VIEW_KINDS`).
import { type QueryClient, useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { objectTarget, type Permissions } from "@/auth/permissions";
import { type Certificate, useCertificates } from "@/certs/api";
import { type LoadBalancer, LBS_KEY } from "@/lb/lb";

export type TlsCertificate = components["schemas"]["TlsCertificateView"];
export type LbCertView = components["schemas"]["LbCertView"];

/** 모든 노드가 알려야 쓸 수 있는 기능 */
const LB_TLS_FEATURE = "lb-tls";
const TLS_CERTIFICATES_KEY = ["tls-certificates"] as const;

export function useTlsCertificates() {
  return useQuery({
    queryKey: TLS_CERTIFICATES_KEY,
    queryFn: () => call(api.GET("/tls-certificates")),
    select: (list) => list.items,
  });
}

/** 부하 분산기의 보기가 인증서 이름과 끝나는 때를 담으므로 함께 다시 읽는다. */
export async function refreshTlsCertificates(queryClient: QueryClient) {
  await Promise.all(
    [TLS_CERTIFICATES_KEY, LBS_KEY].map((queryKey) => queryClient.invalidateQueries({ queryKey })),
  );
}

/** 노드를 읽을 수 없으면 모르므로 고르게 두고 서버가 알린다. */
export function tlsReady(nodes: readonly Node[] | undefined): boolean {
  return !nodes || nodes.every((n) => (n.status.features ?? []).includes(LB_TLS_FEATURE));
}

/** 작성기의 인증서 고르기 하나(`id`는 `certKey`). 이름이 없으면 볼 수 없는 것 */
export interface CertChoice {
  id: string;
  name?: string;
  names: string[];
}

/**
 * 붙일 수 있는 인증서: 올린 것은 그 인증서의 `network.config`, ACME는 `cluster.admin`(서버 `load_balancers::tls::check`와 같다).
 * 이미 붙은 것은 권한이 없어도 그대로 둘 수 있으므로 함께 낸다.
 */
export function certChoices(
  uploaded: readonly TlsCertificate[],
  acme: readonly Certificate[],
  perms: Permissions,
  lb: LoadBalancer | null,
  /** ACME 인증서의 사용 위치. 서버는 그 위치로 만든 것만 받는다. */
  install: Certificate["spec"]["install"] = "load_balancer",
): CertChoice[] {
  const out: CertChoice[] = [
    ...uploaded
      .filter((c) => perms.has("network.config", objectTarget("tls-certificate", c)))
      .map((c) => ({ id: `uploaded:${c.id}`, name: c.name, names: c.names })),
    ...(perms.has("cluster.admin") ? acme : [])
      .filter((c) => c.spec.install === install)
      .map((c) => ({ id: `acme:${c.id}`, name: c.name, names: c.spec.names })),
  ];
  for (const c of lb?.certificates ?? []) {
    const id =
      "uploaded" in c.certificate
        ? `uploaded:${c.certificate.uploaded}`
        : `acme:${c.certificate.acme}`;
    if (!out.some((x) => x.id === id)) {
      out.push({ id, names: [], ...(c.name && { name: c.name }) });
    }
  }
  return out;
}

/** 작성기가 쓰는 두 목록(ACME는 읽을 수 있을 때만) */
export function useCertChoices(perms: Permissions, lb: LoadBalancer | null) {
  const uploaded = useTlsCertificates();
  const acme = useCertificates(perms.reads("certificate"));
  return {
    ready: !uploaded.isPending && !acme.isLoading,
    choices: certChoices(uploaded.data ?? [], acme.data ?? [], perms, lb),
  };
}
