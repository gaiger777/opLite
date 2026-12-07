// 빈 볼륨 빠른 카드(만들기 개편 설계 §10 #6 — Q): 이름 `data-N`·크기 두 칸, 풀(여유 가장 큰 풀 — 여유 막대)·형식(풀의 기본)은 "자동"
// 칩. 이름 칸에 초점, Enter 한 번이면 만든다(`POST /volumes` 본문은 옛 대화상자 그대로).
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { StoragePool } from "@/api/types";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { UsageBar } from "@/components/UsageBar";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { nameFrom, roomiestPool } from "@/composer/suggest";
import { formatBytes } from "@/lib/format";
import { pairText } from "@/physical/disks";
import { choosablePools, fullestCapacity, poolCapacity, poolFormats } from "@/storage/pools";
import { clusterHas, LVM_SHARED_QCOW2 } from "@/storage/san";
import { usePoolNodes } from "@/storage/usePoolNodes";
import { volumeNameError } from "@/storage/volumes";
import { trackTask } from "@/tasks/tasks";
import { gibToBytes } from "@/vms/form";

type Format = components["schemas"]["ImageFormat"];

interface Values {
  /** 비면 자동 이름 */
  name: string | null;
  size: string;
  /** 비면 자동 풀 */
  pool: string | null;
  /** 비면 풀의 기본 형식 */
  format: Format | null;
}

/** 옛 대화상자의 본문 그대로 */
export function volumeBody(name: string, pool: string, size: number, format: Format) {
  return { name, spec: { pool, size_bytes: size, format } };
}

export function VolumeCard({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const { t, i18n } = useTranslation();
  const pools = useList("storage-pool");
  const volumes = useList("volume");
  const nodes = usePoolNodes();
  // 서버는 풀을 쓸 수 있는 온라인 노드에 볼륨을 만든다. 그런 노드가 없는 풀은 고를 수 없다(노드를 읽지 못하면 모두).
  const usable = choosablePools(pools.data ?? [], nodes);
  const taken = (volumes.data ?? []).map((v) => v.name);
  const best = roomiestPool(usable, nodes ?? []);
  // 공유 LVM은 모든 노드가 LV 위 qcow2를 알면 qcow2(기본)·raw를 고르고 형식마다 한 줄 설명(계획 91)
  const sharedQcow2 = clusterHas(nodes, LVM_SHARED_QCOW2);

  const resolved = (v: Values) => {
    const pool = v.pool ?? best?.value.name ?? "";
    const chosen = usable.find((p) => p.name === pool);
    const formats = poolFormats(chosen, sharedQcow2);
    const format = v.format && formats.includes(v.format) ? v.format : formats[0];
    const shared = chosen?.spec.backend.kind === "lvm-shared" && formats.length > 1;
    return { name: v.name ?? nameFrom("volume", { taken }), pool, format, formats, shared };
  };
  const free = (p: StoragePool | undefined) => {
    const c = p && fullestCapacity(poolCapacity(p, nodes ?? []));
    return c && c.total > 0 ? c : undefined;
  };

  if (pools.isError) {
    return open ? <ListPending error={pools.error} /> : null;
  }
  return (
    <QuickCreate<Values>
      title={t("volumes.createTitle")}
      openLabel={t("volumes.createTitle")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => ({ name: null, size: "16", pool: null, format: null })}
      fields={(v, set) => (
        <>
          <Field
            id="volume-name"
            label={t("common.name")}
            help={t("storageCreate.help.volumes.name")}
          >
            {(a11y) => (
              <Input
                id="volume-name"
                value={resolved(v).name}
                onChange={(e) => set({ name: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id="volume-size"
            label={t("vmForm.sizeGib")}
            help={t("storageCreate.help.volumes.size")}
            info="volumes.size"
          >
            {(a11y) => (
              <Input
                id="volume-size"
                inputMode="decimal"
                value={v.size}
                onChange={(e) => set({ size: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        </>
      )}
      chips={(v, set) => {
        const r = resolved(v);
        const chosen = usable.find((p) => p.name === r.pool);
        const room = free(chosen);
        return [
          {
            id: "pool",
            label: t("volumes.pool"),
            value: r.pool || "—",
            why: v.pool === null && best ? t(`composer.why.${best.why}`) : undefined,
            field: (
              <Field
                id="volume-pool"
                label={t("volumes.pool")}
                help={t("storageCreate.help.volumes.pool")}
              >
                {(a11y) => (
                  <div className="flex flex-col gap-1.5">
                    <NativeSelect
                      id="volume-pool"
                      className="w-full"
                      value={r.pool}
                      onChange={(e) => set({ pool: e.target.value })}
                      {...a11y}
                    >
                      {r.pool === "" && <NativeSelectOption value="">—</NativeSelectOption>}
                      {usable.map((p) => {
                        const c = free(p);
                        return (
                          <NativeSelectOption key={p.id} value={p.name}>
                            {c
                              ? `${p.name} · ${t("storageCreate.free", { size: formatBytes(c.free) })}`
                              : p.name}
                          </NativeSelectOption>
                        );
                      })}
                    </NativeSelect>
                    {room && chosen && (
                      <UsageBar
                        label={chosen.name}
                        value={room.total - room.free}
                        total={room.total}
                        text={pairText(room.total - room.free, room.total)}
                      />
                    )}
                  </div>
                )}
              </Field>
            ),
          },
          {
            id: "format",
            label: t("volumes.format"),
            value: r.format,
            why: v.format === null ? t("storageCreate.volume.why.format") : undefined,
            field: (
              <Field
                id="volume-format"
                label={t("volumes.format")}
                help={
                  r.shared && i18n.exists("san.volumes.formatQcow2")
                    ? t(r.format === "qcow2" ? "san.volumes.formatQcow2" : "san.volumes.formatRaw")
                    : t("help.volumes.format")
                }
                info="volumes.format"
              >
                {(a11y) => (
                  <NativeSelect
                    id="volume-format"
                    className="w-full"
                    value={r.format}
                    onChange={(e) => set({ format: e.target.value as Format })}
                    {...a11y}
                  >
                    {r.formats.map((f) => (
                      <NativeSelectOption key={f} value={f}>
                        {f}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            ),
          },
        ];
      }}
      problem={(v) => {
        const r = resolved(v);
        const nameError = volumeNameError(r.name, taken);
        return nameError
          ? t(nameError)
          : gibToBytes(v.size) === undefined
            ? t("vmForm.errors.size")
            : r.pool === ""
              ? t(
                  pools.isSuccess && usable.length === 0
                    ? "storageCreate.volume.noPool"
                    : "vmForm.errors.pool",
                )
              : null;
      }}
      onCreate={async (v) => {
        const r = resolved(v);
        const task = await call(
          api.POST("/volumes", { body: volumeBody(r.name, r.pool, gibToBytes(v.size)!, r.format) }),
        );
        trackTask(task, t("tasks.op.volume-create", { target: r.name }));
        return t("storageCreate.volume.created", { name: r.name });
      }}
    />
  );
}
