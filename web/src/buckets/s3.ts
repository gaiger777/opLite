// S3 게이트웨이(계획 195)의 질의와 폼 셈. 설정과 게이트웨이의 상태는 `GET /ceph/s3`가 준다(껐으면 404).
import { useQuery } from "@tanstack/react-query";

import { ApiError, call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { CEPH_KEY } from "@/ceph/ceph";

type Schemas = components["schemas"];
export type S3View = Schemas["CephS3View"];
export type S3GatewayState = Schemas["S3GatewayState"];

/** 서버 `node::CEPH_S3` */
export const CEPH_S3_FEATURE = "ceph-s3";

/** 켜지 않았으면(404) `null` */
export function useS3(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: [...CEPH_KEY, "s3"],
    queryFn: async (): Promise<S3View | null> => {
      try {
        return await call(api.GET("/ceph/s3"));
      } catch (err) {
        if (err instanceof ApiError && err.status === 404) {
          return null;
        }
        throw err;
      }
    },
    enabled,
    refetchInterval: 5_000,
  });
}

export interface S3Values {
  host: string;
  /** 쉼표·공백으로 나눈 주소/접두사. 비면 노드의 주소를 쓴다(앞에 로드 밸런서를 둔 곳). */
  addresses: string;
  port: string;
  /** `certKey`. 비면 클러스터 CA가 발급한다. */
  certificate: string;
  /** 켤 때만: 게이트웨이를 둘 노드. 비면 서버가 여유 메모리가 많은 둘을 고른다. */
  nodes: string[];
}

export const addressList = (text: string) => text.split(/[\s,]+/).filter(Boolean);

/** 서버 `s3::MAX_HOST`(인증서의 `*.이름`까지 들어가는 길이)와 관리 API의 포트 */
const MAX_HOST = 189;
const API_PORT = 8006;

/** 서버 `CephS3::validate`의 모양만 미리 본다: 점이 있는 소문자 DNS 이름(IP 주소가 아닌), IPv4/접두사, 포트 */
export function s3Errors(v: S3Values) {
  const port = Number(v.port);
  return {
    host:
      v.host.length > MAX_HOST ||
      /^[\d.]+$/.test(v.host) ||
      !/^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/.test(v.host)
        ? "buckets.s3.errors.host"
        : undefined,
    addresses: addressList(v.addresses).every((a) => /^\d{1,3}(\.\d{1,3}){3}\/\d{1,2}$/.test(a))
      ? undefined
      : "buckets.s3.errors.addresses",
    port:
      /^\d+$/.test(v.port) && port >= 1 && port <= 65535 && port !== API_PORT
        ? undefined
        : "buckets.s3.errors.port",
  };
}
