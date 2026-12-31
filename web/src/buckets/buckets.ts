// S3 버킷(계획 195)의 질의와 셈: 상태, 폼 검사, 요청 본문, 클라이언트에 붙여 넣을 설정. 비밀 키는 만든 응답에만 있고 어디에도 두지 않는다.
import { useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { gibToBytes } from "@/vms/form";

type Schemas = components["schemas"];
export type Bucket = Awaited<ReturnType<typeof fetchBuckets>>["items"][number];
export type BucketKey = NonNullable<Bucket["spec"]["keys"]>[number];
export type KeyAccess = Schemas["KeyAccess"];
export type CreatedKey = Schemas["BucketKeyCreated"];
export type Connection = Schemas["BucketConnection"];

/** 서버 `node::S3_BUCKETS` */
export const BUCKETS_FEATURE = "s3-buckets";
/** 서버 `bucket::MAX_KEYS`·`MAX_SOURCES` */
export const MAX_KEYS = 50;
const MAX_SOURCES = 8;
const GIB = 1024 ** 3;
const DAY_MS = 24 * 3_600_000;
export const ACCESS: readonly KeyAccess[] = ["read_write", "read_only", "write_only"];

export const BUCKETS_KEY = ["buckets"] as const;

const fetchBuckets = () => call(api.GET("/buckets"));

/** 크기와 준비는 Task가 끝난 뒤 바뀌므로 자주 다시 읽는다. */
export function useBuckets(enabled: boolean) {
  return useQuery({
    queryKey: BUCKETS_KEY,
    queryFn: fetchBuckets,
    select: (list) => list.items,
    enabled,
    refetchInterval: 5_000,
  });
}

/** S3 클라이언트에 적을 값. S3를 켜지 않았으면 오류(409 `s3_not_enabled`)다. */
export function useConnection(bucket: string) {
  return useQuery({
    queryKey: [...BUCKETS_KEY, bucket, "connection"],
    queryFn: () =>
      call(api.GET("/buckets/{key}/connection", { params: { path: { key: bucket } } })),
  });
}

export type BucketState =
  "ready" | "creating" | "deleting" | "createFailed" | "deleteFailed" | "applyFailed";

/** 서버는 끊기거나 실패한 만들기·삭제에도 `error`를 남긴다. 할 일이 서로 달라 셋을 가린다. */
export function bucketState({ status }: Bucket): BucketState {
  if (status.deleting) {
    return status.error ? "deleteFailed" : "deleting";
  }
  if (!status.ready) {
    return status.error ? "createFailed" : "creating";
  }
  return status.error ? "applyFailed" : "ready";
}

export type KeyState = "active" | "expiring" | "expired" | "disabled" | "replaced" | "creating";

/** 만료 7일 전부터 알린다(서버 경보 `bucket_key_expiring`과 같은 날수). */
export function keyState(key: BucketKey, now: number): KeyState {
  if (!key.access_key) {
    return "creating";
  }
  if (key.disabled) {
    return "disabled";
  }
  if (key.expires_at !== undefined && key.expires_at <= now) {
    return "expired";
  }
  if (key.replaced) {
    return "replaced";
  }
  return key.expires_at !== undefined && key.expires_at <= now + 7 * DAY_MS ? "expiring" : "active";
}

export interface BucketValues {
  /** 크기 제한(GiB). 비면 제한 없음 */
  limit: string;
  /** 객체 수 제한. 비면 제한 없음 */
  objects: string;
  versioning: boolean;
  /** 객체 잠금(만들 때만 켠다) */
  locked: boolean;
  lockDays: string;
  /** 자동 삭제(일). 비면 하지 않음 */
  expire: string;
  oldVersions: string;
}

export const NEW_BUCKET: BucketValues = {
  limit: "",
  objects: "",
  versioning: false,
  locked: false,
  lockDays: "30",
  expire: "",
  oldVersions: "",
};

export function valuesOf({ spec }: Bucket): BucketValues {
  const text = (n: number | undefined) => (n === undefined ? "" : String(n));
  return {
    limit: spec.quota_bytes === undefined ? "" : String(+(spec.quota_bytes / GIB).toFixed(3)),
    objects: text(spec.quota_objects),
    versioning: !!spec.versioning,
    locked: spec.lock_days !== undefined,
    lockDays: text(spec.lock_days ?? 30),
    expire: text(spec.lifecycle?.expire_days),
    oldVersions: text(spec.lifecycle?.old_versions_days),
  };
}

const whole = (text: string, max: number) =>
  /^\d{1,15}$/.test(text) && Number(text) >= 1 && Number(text) <= max;
const days = (text: string) => whole(text, 3650);

/** 버킷 이름(서버 `bucket::validate_name`): 3~63자, 소문자·숫자·-, 양 끝은 글자나 숫자 */
export function validBucketName(name: string): boolean {
  return /^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$/.test(name);
}

export function bucketErrors(v: BucketValues) {
  return {
    limit:
      // 서버의 가장 작은 제한은 1 MiB다.
      v.limit !== "" && !((gibToBytes(v.limit) ?? 0) >= 2 ** 20)
        ? "buckets.errors.limit"
        : undefined,
    objects:
      v.objects !== "" && !whole(v.objects, Number.MAX_SAFE_INTEGER)
        ? "buckets.errors.objects"
        : undefined,
    lockDays: v.locked && !days(v.lockDays) ? "buckets.errors.days" : undefined,
    expire: v.expire !== "" && !days(v.expire) ? "buckets.errors.days" : undefined,
    oldVersions: v.oldVersions !== "" && !days(v.oldVersions) ? "buckets.errors.days" : undefined,
  };
}

/** 폼의 값을 서버의 칸으로. 비운 제한은 null이다(`PATCH`에서 푼다). */
export function bucketSettings(v: BucketValues) {
  return {
    quota_bytes: v.limit === "" ? null : gibToBytes(v.limit)!,
    quota_objects: v.objects === "" ? null : Number(v.objects),
    versioning: v.versioning || v.locked,
    lock_days: v.locked ? Number(v.lockDays) : null,
    lifecycle: {
      ...(v.expire !== "" && { expire_days: Number(v.expire) }),
      ...(v.oldVersions !== "" && { old_versions_days: Number(v.oldVersions) }),
    },
  };
}

/** 수정한 칸만. 그사이 다른 사람이 바꾼 칸을 되돌리지 않는다. */
export function changedSettings(from: BucketValues, to: BucketValues) {
  const [a, { lock_days, ...b }] = [bucketSettings(from), bucketSettings(to)];
  const same = (k: keyof typeof b) => JSON.stringify(a[k]) === JSON.stringify(b[k]);
  return {
    ...(!same("quota_bytes") && { quota_bytes: b.quota_bytes }),
    ...(!same("quota_objects") && { quota_objects: b.quota_objects }),
    ...(!same("versioning") && { versioning: b.versioning }),
    ...(!same("lifecycle") && { lifecycle: b.lifecycle }),
    ...(lock_days !== null && lock_days !== a.lock_days && { lock_days }),
  };
}

export type Expiry = "never" | "30" | "90" | "365" | "keep";

export interface KeyValues {
  name: string;
  access: KeyAccess;
  expiry: Expiry;
  /** 허용 주소(쉼표·공백으로 나눔). 비면 어디서나 */
  sources: string;
}

export const sourceList = (text: string) => text.split(/[\s,]+/).filter(Boolean);

/** 주소나 대역의 모양만 본다. 값은 서버가 확인한다. */
const looksLikeCidr = (s: string) =>
  /^(\d{1,3}(\.\d{1,3}){3}(\/\d{1,2})?|[0-9a-fA-F:]*:[0-9a-fA-F:.]*(\/\d{1,3})?)$/.test(s);

export function keyErrors(v: KeyValues) {
  const sources = sourceList(v.sources);
  return {
    // 교체하면 옛 키의 이름 뒤에 `-old`가 붙어 63자가 되므로 59자까지다.
    name: !/^[a-z0-9]([a-z0-9-]{0,57}[a-z0-9])?$/.test(v.name)
      ? "buckets.errors.keyName"
      : undefined,
    sources:
      sources.length > MAX_SOURCES || !sources.every(looksLikeCidr)
        ? "buckets.errors.sources"
        : undefined,
  };
}

export function expiresAt(expiry: Expiry, now: number): number | null {
  return expiry === "never" || expiry === "keep" ? null : now + Number(expiry) * DAY_MS;
}

export type Tool = "aws" | "rclone" | "env";
export const TOOLS: readonly Tool[] = ["aws", "rclone", "env"];

/** 클러스터 CA 인증서를 받아 둘 파일 이름 */
export const CA_FILE = "orbivisor-ca.pem";

/** 붙여 넣을 설정. 키를 주지 않으면 자리만 적는다. 예시 명령은 그 키의 권한으로 되는 것만 넣는다. */
export function snippet(
  tool: Tool,
  bucket: string,
  { endpoint, region, ca_pem }: Connection,
  key?: Pick<CreatedKey, "access_key" | "secret_key">,
  access: KeyAccess = "read_write",
): string {
  const id = key?.access_key ?? "<ACCESS_KEY>";
  const secret = key?.secret_key ?? "<SECRET_KEY>";
  const write = access !== "read_only";
  switch (tool) {
    case "aws":
      return [
        `export AWS_ACCESS_KEY_ID=${id}`,
        `export AWS_SECRET_ACCESS_KEY=${secret}`,
        `export AWS_DEFAULT_REGION=${region}`,
        ...(ca_pem ? [`export AWS_CA_BUNDLE=$PWD/${CA_FILE}`] : []),
        ...(access !== "write_only" ? [`aws --endpoint-url ${endpoint} s3 ls s3://${bucket}`] : []),
        `aws --endpoint-url ${endpoint} s3 cp ${write ? `file.txt s3://${bucket}/` : `s3://${bucket}/file.txt .`}`,
      ].join("\n");
    case "rclone":
      return [
        "[orbivisor]",
        "type = s3",
        "provider = Ceph",
        `endpoint = ${endpoint}`,
        `region = ${region}`,
        `access_key_id = ${id}`,
        `secret_access_key = ${secret}`,
        // 버킷 하나의 키라 버킷을 만들어 보지 않게 한다.
        "no_check_bucket = true",
        "",
        `# rclone ${ca_pem ? `--ca-cert ${CA_FILE} ` : ""}copy ${write ? `./data orbivisor:${bucket}` : `orbivisor:${bucket} ./data`}`,
      ].join("\n");
    case "env":
      return [
        `S3_ENDPOINT=${endpoint}`,
        `S3_REGION=${region}`,
        `S3_BUCKET=${bucket}`,
        `S3_ACCESS_KEY=${id}`,
        `S3_SECRET_KEY=${secret}`,
        "S3_FORCE_PATH_STYLE=true",
      ].join("\n");
  }
}
