// 이미 있는 Ceph 풀의 정책 바꾸기(계획 131-1): 풀 표 행 ⋯ "정책 바꾸기". 값을 고르면 서버에 미리 보기를 묻고(바꾸지 않음) 데이터
// 옮김·장애 영역 하나를 잃을 때 I/O 멈춤·다시 채울 자리를 보인 뒤 풀 이름을 다시 쳐서 바꾼다. 거절(자리 모자람·min_size 1 확인
// 없음)은 서버의 글을 그대로 보인다.
import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type {
  CephPoolChangePreview,
  CephPoolChangeRequest,
  OsdReport,
  PoolReport,
} from "@/api/types";
import { CEPH_KEY, deviceClasses } from "@/ceph/ceph";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { RowActions, useOpener } from "@/components/RowActions";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { trackTask } from "@/tasks/tasks";

/** 고르는 장애 영역(계획 131-2가 랙·줄·방을 더한다) */
export const POOL_DOMAINS = ["host", "osd"] as const;
export type PoolDomain = (typeof POOL_DOMAINS)[number];

/** 대화상자의 값: 빈 문자열은 "그대로" */
export interface PoolPolicyForm {
  size: string;
  minSize: string;
  /** "" 그대로, "any" 모든 장치, 아니면 장치 종류 */
  deviceClass: string;
  /** "" 그대로 */
  domain: string;
  allowMinSizeOne: boolean;
}

export const EMPTY_FORM: PoolPolicyForm = {
  size: "",
  minSize: "",
  deviceClass: "",
  domain: "",
  allowMinSizeOne: false,
};

/** 대화상자의 값으로 만든 요청 본문(장치 종류나 장애 영역을 고르면 자리 전체를 새로 — 안 고른 쪽은 지금 값) */
export function changeRequest(form: PoolPolicyForm, pool: PoolReport): CephPoolChangeRequest {
  const body: CephPoolChangeRequest = {};
  if (form.size) body.size = Number(form.size);
  if (form.minSize) body.min_size = Number(form.minSize);
  if (form.deviceClass || form.domain) {
    const cls = form.deviceClass || pool.device_class || "any";
    const domain = form.domain || pool.failure_domain || "host";
    body.placement = {
      ...(cls === "any" ? {} : { device_class: cls }),
      failure_domain: domain as PoolDomain,
    };
  }
  if (form.allowMinSizeOne) body.allow_min_size_one = true;
  return body;
}

/** 풀 표 행의 동작: Orbivisor 풀(이레이저 코딩이 아닌 것)만 정책을 바꿀 수 있다. */
export function PoolActions({ pool, osds }: { pool: PoolReport; osds: OsdReport[] }) {
  const { t } = useTranslation();
  const opener = useOpener();
  const [open, setOpen] = useState(false);
  const reason = pool.erasure
    ? t("ceph.poolChange.erasure")
    : !pool.orbivisor_pool
      ? t("ceph.poolChange.foreign")
      : null;
  return (
    <>
      <RowActions
        name={pool.name}
        items={[
          {
            id: "policy",
            label: t("ceph.poolChange.action"),
            reason,
            onSelect: (el) => opener.from(el, () => setOpen(true)),
          },
        ]}
      />
      {open && (
        <PoolPolicyDialog
          pool={pool}
          osds={osds}
          onClose={() => setOpen(false)}
          returnFocus={opener.ref}
        />
      )}
    </>
  );
}

function PoolPolicyDialog({
  pool,
  osds,
  onClose,
  returnFocus,
}: {
  pool: PoolReport;
  osds: OsdReport[];
  onClose(): void;
  returnFocus: React.RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [form, setForm] = useState<PoolPolicyForm>(EMPTY_FORM);
  const ids = { size: useId(), min: useId(), cls: useId(), domain: useId(), one: useId() };
  const body = changeRequest(form, pool);
  const changed = form.size || form.minSize || form.deviceClass || form.domain;
  const preview = useQuery({
    queryKey: ["ceph", "pool-preview", pool.name, body],
    queryFn: () =>
      call(
        api.POST("/ceph/pools/{pool}/preview", {
          params: { path: { pool: pool.name } },
          body,
        }),
      ),
    enabled: !!changed,
    retry: false,
    placeholderData: keepPreviousData,
  });
  const set = (patch: Partial<PoolPolicyForm>) => setForm((f) => ({ ...f, ...patch }));
  const classes = deviceClasses(osds);
  const shown = changed && !preview.isError ? preview.data : undefined;
  return (
    <ConfirmDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("ceph.poolChange.title", { pool: pool.name })}
      description={t("ceph.poolChange.text")}
      confirmLabel={t("ceph.poolChange.confirm")}
      typeToConfirm={pool.name}
      confirmDisabled={!changed || !shown || preview.isFetching}
      returnFocus={returnFocus}
      onConfirm={async () => {
        const task = await call(
          api.POST("/ceph/pools/{pool}/policy", { params: { path: { pool: pool.name } }, body }),
        );
        trackTask(task, t("tasks.op.ceph-pool-change", { pool: pool.name }));
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
      }}
    >
      <div className="grid grid-cols-2 gap-2">
        <Label htmlFor={ids.size}>{t("ceph.pool.size")}</Label>
        <NativeSelect
          id={ids.size}
          value={form.size}
          onChange={(e) => set({ size: e.target.value })}
        >
          <NativeSelectOption value="">
            {t("ceph.poolChange.keep", { value: pool.size ?? "—" })}
          </NativeSelectOption>
          {[1, 2, 3].map((n) => (
            <NativeSelectOption key={n} value={String(n)}>
              {n}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <Label htmlFor={ids.min}>{t("ceph.poolChange.minSize")}</Label>
        <NativeSelect
          id={ids.min}
          value={form.minSize}
          onChange={(e) => set({ minSize: e.target.value })}
        >
          <NativeSelectOption value="">
            {t(form.size ? "ceph.poolChange.auto" : "ceph.poolChange.keep", {
              value: pool.min_size ?? "—",
            })}
          </NativeSelectOption>
          {[1, 2, 3].map((n) => (
            <NativeSelectOption key={n} value={String(n)}>
              {n}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <Label htmlFor={ids.cls}>{t("ceph.policy.deviceClass")}</Label>
        <NativeSelect
          id={ids.cls}
          value={form.deviceClass}
          onChange={(e) => set({ deviceClass: e.target.value })}
        >
          <NativeSelectOption value="">
            {t("ceph.poolChange.keep", { value: pool.device_class ?? t("ceph.policy.anyClass") })}
          </NativeSelectOption>
          <NativeSelectOption value="any">{t("ceph.policy.anyClass")}</NativeSelectOption>
          {classes.map((c) => (
            <NativeSelectOption key={c} value={c}>
              {c}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <Label htmlFor={ids.domain}>{t("ceph.policy.domain")}</Label>
        <NativeSelect
          id={ids.domain}
          value={form.domain}
          onChange={(e) => set({ domain: e.target.value })}
        >
          <NativeSelectOption value="">
            {t("ceph.poolChange.keep", {
              value: pool.failure_domain
                ? t(`ceph.policy.domains.${pool.failure_domain}`, {
                    defaultValue: pool.failure_domain,
                  })
                : "—",
            })}
          </NativeSelectOption>
          {POOL_DOMAINS.map((d) => (
            <NativeSelectOption key={d} value={d}>
              {t(`ceph.policy.domains.${d}`)}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </div>
      <div className="flex items-start gap-2">
        <Checkbox
          id={ids.one}
          checked={form.allowMinSizeOne}
          onCheckedChange={(v) => set({ allowMinSizeOne: v === true })}
        />
        <Label htmlFor={ids.one} className="leading-snug">
          {t("ceph.poolChange.allowOne")}
        </Label>
      </div>
      {changed && preview.isError && (
        <p role="status" className="text-sm text-destructive">
          {errorMessage(t, preview.error)}
        </p>
      )}
      {shown && <PreviewLines preview={shown} />}
    </ConfirmDialog>
  );
}

/** 미리 보기: 바뀐 값, 데이터 옮김·쓰기·비움, 장애 영역 하나를 잃을 때 */
export function PreviewLines({ preview }: { preview: CephPoolChangePreview }) {
  const { t } = useTranslation();
  const { before, after } = preview;
  const lines = [
    t("ceph.poolChange.sizes", {
      before: `${before.size}/${before.min_size}`,
      after: `${after.size}/${after.min_size}`,
    }),
    preview.moves_data
      ? t("ceph.poolChange.moves", { size: formatBytes(preview.written_bytes) })
      : preview.written_bytes > 0
        ? t("ceph.poolChange.writes", { size: formatBytes(preview.written_bytes) })
        : null,
    preview.freed_bytes > 0
      ? t("ceph.poolChange.frees", { size: formatBytes(preview.freed_bytes) })
      : null,
    t(preview.loss_blocks_io ? "ceph.poolChange.lossBlocks" : "ceph.poolChange.lossServes"),
    t(preview.refill ? "ceph.poolChange.refill" : "ceph.poolChange.noRefill", {
      places: preview.places,
    }),
  ].filter((l): l is string => !!l);
  const warn = new Set(preview.warnings);
  return (
    <ul aria-label={t("ceph.poolChange.preview")} className="flex flex-col gap-1 text-sm">
      {lines.map((l) => (
        <li key={l}>{l}</li>
      ))}
      {warn.has("min-size-one") && (
        <li className="text-warning-fg">{t("ceph.poolChange.minOne")}</li>
      )}
      {warn.has("osd-domain") && <li className="text-warning-fg">{t("ceph.policy.osdDomain")}</li>}
    </ul>
  );
}
