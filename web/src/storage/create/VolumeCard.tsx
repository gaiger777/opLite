// 빈 볼륨 빠른 카드(만들기 개편 설계 §10 #6 — Q): 이름 `data-N`·크기 두 칸, 풀(여유 가장 큰 풀 — 여유 막대)·형식(풀의 기본)은 "자동"
// 칩. 이름 칸에 초점, Enter 한 번이면 만든다(`POST /volumes` 본문은 옛 대화상자 그대로). 계획 97: "원본" 칩으로 기존 디스크 볼륨을
// 복사해 만든다(계획 88 `source.volume` — 같은 풀, 크기는 원본 이상, 기능 `volume-snapshots`).
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { StoragePool, Volume } from "@/api/types";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { UsageBar } from "@/components/UsageBar";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { nameFrom, roomiestPool } from "@/composer/suggest";
import { formatBytes } from "@/lib/format";
import { usePermissions } from "@/auth/usePermissions";
import { defaultProvider, encryptionReady, useKeyProviders } from "@/encryption/model";
import { pairText } from "@/physical/disks";
import { choosablePools, fullestCapacity, poolCapacity, poolFormats } from "@/storage/pools";
import { clusterHas, LVM_SHARED_QCOW2 } from "@/storage/san";

/** 볼륨 원본(계획 88)을 아는 노드의 기능 */
const VOLUME_SNAPSHOTS = "volume-snapshots";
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
  /** 복사할 볼륨 id(비면 빈 볼륨) */
  source: string | null;
  /** 암호화(계획 103): null이면 평문, 빈 글이면 기본 키 공급자, 아니면 그 공급자 */
  encrypt: string | null;
}

/** 복사 원본이 될 수 있는 볼륨: 준비된 디스크 볼륨(ISO·연속 복제의 디스크 아님) */
export function copySources(volumes: readonly Volume[]): Volume[] {
  return volumes
    .filter(
      (v) =>
        v.status.phase === "ready" && (v.spec.content ?? "disk") === "disk" && !v.spec.replica_of,
    )
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

/** 원본 크기를 GiB로 올림한 칸 값 */
export function sourceGib(bytes: number): string {
  return String(Math.max(1, Math.ceil(bytes / 1024 ** 3)));
}

/** 옛 대화상자의 본문 그대로 */
export function volumeBody(
  name: string,
  pool: string,
  size: number,
  format: Format,
  source?: string,
  encrypt?: string | null,
) {
  return {
    name,
    spec: {
      pool,
      size_bytes: size,
      format,
      // 암호화 요청(`{}` — 기본 공급자, `{provider}`)
      ...(encrypt != null && { encryption: encrypt ? { provider: encrypt } : {} }),
    },
    ...(source !== undefined && { source: { volume: source } }),
  };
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
  // 복사 원본(계획 97 B): 모든 노드가 볼륨 원본을 알 때만
  const sources = clusterHas(nodes, VOLUME_SNAPSHOTS) ? copySources(volumes.data ?? []) : [];
  // 암호화(계획 103): 모든 노드가 알고 키 공급자가 있을 때만 칩을 보인다(복사본은 원본을 따른다)
  const providers = useKeyProviders(usePermissions().has("cluster.read"));
  const keyProviders = encryptionReady(nodes) ? (providers.data ?? []) : [];
  const fallback = defaultProvider(keyProviders)?.name ?? "";

  const resolved = (v: Values) => {
    const source = sources.find((x) => x.id === v.source);
    // 복사는 같은 풀 안에서만 — 풀은 원본의 풀
    const pool = source?.spec.pool ?? v.pool ?? best?.value.name ?? "";
    const chosen = usable.find((p) => p.name === pool);
    const formats = poolFormats(chosen, sharedQcow2);
    const preferred = v.format ?? source?.spec.format ?? null;
    const format = preferred && formats.includes(preferred) ? preferred : formats[0];
    const shared = chosen?.spec.backend.kind === "lvm-shared" && formats.length > 1;
    return {
      name: v.name ?? nameFrom("volume", { taken }),
      pool,
      format,
      formats,
      shared,
      source,
      size: v.size,
    };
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
      initial={() => ({
        name: null,
        size: "16",
        pool: null,
        format: null,
        source: null,
        encrypt: null,
      })}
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
                value={resolved(v).size}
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
        const sourceChip = {
          id: "source",
          label: t("storageCreate.volume.source"),
          value: r.source ? r.source.name : t("storageCreate.volume.empty"),
          field: (
            <Field
              id="volume-source"
              label={t("storageCreate.volume.source")}
              help={t("storageCreate.volume.sourceHint")}
            >
              {(a11y) => (
                <NativeSelect
                  id="volume-source"
                  className="w-full"
                  value={v.source ?? ""}
                  onChange={(e) => {
                    const id = e.target.value || null;
                    const picked = sources.find((x) => x.id === id);
                    // 원본을 바꾸면 크기는 그 원본의 크기(GiB 올림), 형식은 원본의 것(자동)
                    set({
                      source: id,
                      size: picked ? sourceGib(picked.spec.size_bytes) : "16",
                      format: null,
                    });
                  }}
                  {...a11y}
                >
                  <NativeSelectOption value="">
                    {t("storageCreate.volume.empty")}
                  </NativeSelectOption>
                  {sources.map((x) => (
                    <NativeSelectOption key={x.id} value={x.id}>
                      {`${x.name} · ${x.spec.pool} · ${formatBytes(x.spec.size_bytes)}`}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ),
        };
        const encryptChip = {
          id: "encryption",
          label: t("storageCreate.volume.encryption"),
          value:
            v.encrypt === null ? t("storageCreate.volume.plain") : v.encrypt || fallback || "—",
          field: (
            <Field
              id="volume-encryption"
              label={t("storageCreate.volume.encryption")}
              help={t("storageCreate.volume.encryptionHint")}
            >
              {(a11y) => (
                <NativeSelect
                  id="volume-encryption"
                  className="w-full"
                  value={v.encrypt === null ? "-" : v.encrypt || fallback}
                  onChange={(e) => {
                    const picked = e.target.value;
                    // 기본 공급자는 빈 글(서버가 기본을 쓴다)
                    set({ encrypt: picked === "-" ? null : picked === fallback ? "" : picked });
                  }}
                  {...a11y}
                >
                  <NativeSelectOption value="-">
                    {t("storageCreate.volume.plain")}
                  </NativeSelectOption>
                  {keyProviders.map((p) => (
                    <NativeSelectOption key={p.id} value={p.name}>
                      {p.spec.default ? t("encryption.providerDefault", { name: p.name }) : p.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ),
        };
        return [
          ...(sources.length > 0 ? [sourceChip] : []),
          ...(keyProviders.length > 0 && !r.source ? [encryptChip] : []),
          {
            id: "pool",
            label: t("volumes.pool"),
            value: r.pool || "—",
            why: r.source
              ? t("storageCreate.volume.why.sourcePool")
              : v.pool === null && best
                ? t(`composer.why.${best.why}`)
                : undefined,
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
                      disabled={r.source !== undefined}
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
            why:
              v.format === null
                ? t(
                    r.source
                      ? "storageCreate.volume.why.sourceFormat"
                      : "storageCreate.volume.why.format",
                  )
                : undefined,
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
        const bytes = gibToBytes(r.size);
        return nameError
          ? t(nameError)
          : bytes === undefined
            ? t("vmForm.errors.size")
            : r.source && bytes < r.source.spec.size_bytes
              ? t("storageCreate.volume.tooSmall", { size: formatBytes(r.source.spec.size_bytes) })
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
          api.POST("/volumes", {
            body: volumeBody(
              r.name,
              r.pool,
              gibToBytes(r.size)!,
              r.format,
              r.source?.id,
              r.source ? null : v.encrypt,
            ),
          }),
        );
        trackTask(task, t("tasks.op.volume-create", { target: r.name }));
        return t("storageCreate.volume.created", { name: r.name });
      }}
    />
  );
}
