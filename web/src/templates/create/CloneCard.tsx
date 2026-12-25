// VM 복제 빠른 카드(만들기 개편 CX-9, 설계 §10 줄 37 — 동작에 붙음): 이름은 `<VM>-clone`(겹치지 않게)으로 채워 있고 Enter 한 번이면
// 복제한다. 원본은 지금 상태(켜져 있어도 된다 — 서버가 임시 스냅샷을 찍어 복제하고 지운다, 계획 157)나 고른 스냅샷, 풀은 자동(원본 디스크의 풀을 복제 Task가 도는 노드에서
// 쓸 수 있으면 "원본과 같은 풀" — 요청은 `pool: null` 그대로, 아니면 그 노드에서 여유가 가장 큰 풀). 둘 다 칩을 누르면 고른다.
// 개수가 2 이상이면 이름에 번호를 붙여 한 번에 복제한다(계획 162 — 요청 하나, 스냅샷 하나라 모두 같은 시점).
// "자세히…"는 SDN 주소·CPU 모델·NUMA 칸을 카드 안에 펼친다. 요청은 옛 대화상자 그대로(`POST /vms/{key}/clone`).
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm, VmSpec } from "@/api/types";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { nameFrom, roomiestPool } from "@/composer/suggest";
import { archOf } from "@/cpu/cpu";
import { CpuChoice, type CpuPick, cpuOverride } from "@/cpu/CpuChoice";
import { numaFrom, numaOverride, type NumaValues, usesHostResources } from "@/numa/numa";
import { NumaChoice } from "@/numa/NumaSection";
import { ipsOverride, ipamNetworkNamed } from "@/sdn/ips";
import { choosablePoolsOn } from "@/storage/pools";
import { usePoolNodes } from "@/storage/usePoolNodes";
import { trackTask } from "@/tasks/tasks";
import { isBusy } from "@/vms/actions";
import { validName } from "@/vms/form";
import { cloneNode } from "@/vms/VmCloneDialog";
import { defaultPattern, expandNames, MAX_BATCH } from "@/vmBuilder/model/batch";

/** 원본 칸에서 "지금 상태"를 뜻하는 값(스냅샷은 id를 쓴다) */
const CURRENT = "current";

interface CloneValues {
  name: string;
  /** 만들 VM 수(칸의 글자) */
  count: string;
  /** 고른 원본(null — 자동) */
  source: string | null;
  /** 고른 풀(null — 자동, "" — 원본과 같은 풀) */
  pool: string | null;
  /** NIC마다 SDN 주소 */
  ips: string[];
  cpu: CpuPick | null;
  numa: NumaValues | null;
}

/** 옛 대화상자의 요청 본문 그대로 */
export function cloneRequest(
  v: { name: string; more?: string[]; source: string; pool: string; ips?: string[][] },
  cpu: ReturnType<typeof cpuOverride>,
  numa: ReturnType<typeof numaOverride>,
) {
  return {
    name: v.name,
    snapshot: v.source === CURRENT ? null : v.source,
    pool: v.pool === "" ? null : v.pool,
    ...cpu,
    ...numa,
    ...(v.ips && { ips: v.ips }),
    ...(v.more?.length && { more: v.more }),
  };
}

/**
 * 만들 VM 이름: 하나면 적은 그대로, 여럿이면 번호를 붙인다(`db-clone` → `db-clone-1`, …; `{n}`을 적으면 그 자리). 번호는 1부터,
 * 이미 있는 이름과 겹치지 않는 데서 시작한다. 개수가 틀리면 빈 목록.
 */
export function cloneNames(name: string, count: string, taken: readonly string[]): string[] {
  const n = /^\d+$/.test(count.trim()) ? Number(count) : 0;
  if (n < 1 || n > MAX_BATCH) {
    return [];
  }
  // 빈 이름이나 `{n}`이 둘인 이름은 그대로 돌려줘 이름 검사에 걸리게 한다.
  if (n === 1 || name === "" || name.split("{n}").length > 2) {
    return [name];
  }
  const used = new Set(taken);
  const at = (first: number) =>
    expandNames({ pattern: defaultPattern(name), first, pad: null, count: n });
  let first = 1;
  // 있는 VM마다 많아야 번호 하나를 막으므로 끝난다.
  while (at(first).some((x) => used.has(x))) {
    first += 1;
  }
  return at(first);
}

const namesText = (names: readonly string[]) =>
  names.length > 3 ? `${names[0]}, ${names[1]}, … ${names.at(-1)}` : names.join(", ");

const cpuOf = (spec: VmSpec): CpuPick => ({
  model: spec.cpu.model ?? "host",
  flags: spec.cpu.flags ?? [],
});

/** 카드 안 칸의 격자(칸 위끝 맞춤 — 도움말 길이가 달라도 들쭉날쭉하지 않게) */
const FIELDS = "grid items-start gap-3 sm:grid-cols-2";

export function CloneCard({ vm, onClose }: { vm: Vm; onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const vms = useList("vm");
  const snapshots = useList("snapshot");
  const pools = useList("storage-pool");
  const volumes = useList("volume");
  const networks = useList("network");
  const nodes = usePoolNodes();
  const perms = usePermissions();
  const [more, setMore] = useState(false);
  // 만들어진 차례(UUIDv7)의 역순: 최근 스냅샷이 위에 온다.
  const ready = (snapshots.data ?? [])
    .filter((s) => s.spec.vm === vm.id && s.status.phase === "ready")
    .sort((a, b) => (a.id < b.id ? 1 : -1));
  // 놓인 노드가 없을 때만 접속한 노드(whoami)가 필요하다.
  const serving = useOptionalPrincipal()?.node?.id;
  // 노드를 정할 때까지는(목록을 읽는 중) 풀을 보이지 않는다.
  const node = cloneNode(vm, volumes.data, serving);
  // 복제 Task는 그 노드에서 돈다. 그 노드에서 준비된 풀만 고른다. 노드를 읽지 못하면 거르지 않고 서버에 맡긴다.
  const usable = choosablePoolsOn(pools.data ?? [], nodes, node);
  const taken = (vms.data ?? []).map((x) => x.name);
  // 서버는 시작·정지 중인 VM을 복제하지 않는다(vm_busy).
  const busy = isBusy(vm);

  const sourceOf = (v: CloneValues) => v.source ?? CURRENT;
  const specOf = (v: CloneValues) =>
    ready.find((s) => s.id === sourceOf(v))?.spec.vm_spec ?? vm.spec;
  /** 자동 풀: 원본 디스크의 풀을 그 노드에서 쓸 수 있으면 같은 풀(""), 아니면 여유가 가장 큰 풀 */
  const autoPool = (v: CloneValues): { pool: string; why: string } | null => {
    const sourcePools = (specOf(v).disks ?? []).map(
      (d) => volumes.data?.find((x) => x.name === d.volume)?.spec.pool,
    );
    if (sourcePools.every((p) => p !== undefined && usable.some((u) => u.name === p))) {
      return { pool: "", why: t("vmSideCreate.clone.why.samePool") };
    }
    const best = node === undefined ? null : roomiestPool(usable, nodes ?? [], { node });
    return best ? { pool: best.value.name, why: t(`composer.why.${best.why}`) } : null;
  };
  const poolOf = (v: CloneValues) => v.pool ?? autoPool(v)?.pool ?? "";
  const nicsOf = (v: CloneValues) => specOf(v).nics ?? [];
  const sdnOf = (v: CloneValues) =>
    nicsOf(v).map((n) => ipamNetworkNamed(networks.data, n.network));
  const sourceText = (id: string) =>
    id === CURRENT
      ? t("vmSideCreate.clone.current")
      : t("vmSideCreate.clone.snapshot", {
          name: ready.find((s) => s.id === id)?.spec.name ?? "—",
        });
  /** 막는 까닭(번역한 글) — 칸 오류는 `problem`이 따로 */
  const blocked = (v: CloneValues): string | null => {
    const source = sourceOf(v);
    if (busy) {
      return t("vmSideCreate.clone.busy");
    }
    // 고른 스냅샷이 사라졌거나 ready가 아니게 되었다. 다른 것으로 바꾸지 않고 다시 고르게 한다.
    if (source !== CURRENT && !ready.some((s) => s.id === source)) {
      return t("vmSideCreate.clone.gone");
    }
    return null;
  };
  const namesOf = (v: CloneValues) => cloneNames(v.name, v.count, taken);
  const many = (v: CloneValues) => namesOf(v).length > 1;
  const ipsOf = (v: CloneValues, errors: Record<string, string>) => {
    // 주소는 한 대의 것이다. 여럿이면 저마다 자동으로 받는다.
    if (many(v)) {
      return undefined;
    }
    const sdn = sdnOf(v);
    return ipsOverride(
      nicsOf(v).map((_, i) => (sdn[i] ? (v.ips[i] ?? "") : "")),
      errors,
      "ips",
    );
  };

  return (
    <div className="flex flex-col gap-3">
      {!snapshots.isSuccess && <ListPending error={snapshots.error} />}
      {!pools.isSuccess ? (
        <ListPending error={pools.error} />
      ) : (
        nodes !== null && node === undefined && <ListPending error={volumes.error} />
      )}
      <QuickCreate<CloneValues>
        title={t("clone.title", { name: vm.name })}
        openLabel={t("clone.title", { name: vm.name })}
        submitLabel={t("vmSideCreate.clone.submit")}
        open
        onOpenChange={(o) => !o && onClose()}
        className="border-0 p-0 shadow-none"
        initial={() => ({
          name: nameFrom("clone", { taken, source: vm.name }),
          count: "1",
          source: null,
          pool: null,
          ips: [],
          cpu: null,
          numa: null,
        })}
        fields={(v, set) => {
          const spec = specOf(v);
          const sdn = sdnOf(v);
          const why = blocked(v) ?? (sourceOf(v) === CURRENT ? t("vmSideCreate.clone.note") : null);
          // 전용 CPU·hugepages 원본을 `vm.dedicated` 없이 복제하면 서버가 거절한다: 배치 칸을 미리 펼친다(리뷰 1 웹 M3).
          const open = more || (usesHostResources(spec) && !perms.anywhere("vm.dedicated"));
          return (
            <div className={FIELDS}>
              <Field
                id="clone-name"
                label={t("vmSideCreate.clone.name")}
                help={
                  many(v)
                    ? t("vmSideCreate.clone.names", { names: namesText(namesOf(v)) })
                    : t("vmSideCreate.clone.help.name")
                }
              >
                {(a11y) => (
                  <Input
                    id="clone-name"
                    autoComplete="off"
                    value={v.name}
                    onChange={(e) => set({ name: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <Field
                id="clone-count"
                label={t("vmSideCreate.clone.count")}
                help={t("vmSideCreate.clone.help.count")}
              >
                {(a11y) => (
                  <Input
                    id="clone-count"
                    inputMode="numeric"
                    value={v.count}
                    onChange={(e) => set({ count: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              {why && (
                <p role="status" className="col-span-full text-sm text-muted-foreground">
                  {why}
                </p>
              )}
              {open &&
                !many(v) &&
                nicsOf(v).map(
                  (nic, i) =>
                    sdn[i] && (
                      <Field
                        key={i}
                        id={`clone-ips-${i}`}
                        label={t("vmSideCreate.clone.nicIps", { n: i + 1, network: nic.network })}
                        help={t("vmForm.nicIpsHint")}
                      >
                        {(a11y) => (
                          <Input
                            id={`clone-ips-${i}`}
                            placeholder={t("vmForm.nicIpsAuto")}
                            value={v.ips[i] ?? ""}
                            onChange={(e) => {
                              const ips = [...v.ips];
                              ips[i] = e.target.value;
                              set({ ips });
                            }}
                            {...a11y}
                          />
                        )}
                      </Field>
                    ),
                )}
              {open && (
                <div className="col-span-full flex flex-col gap-3">
                  <CpuChoice
                    id="clone-cpu"
                    arch={archOf(spec.machine)}
                    value={v.cpu ?? cpuOf(spec)}
                    onChange={(cpu) => set({ cpu })}
                    collapsed
                  />
                  <NumaChoice
                    id="clone-numa"
                    sockets={spec.cpu.sockets ?? 1}
                    value={v.numa ?? numaFrom(spec)}
                    onChange={(numa) => set({ numa })}
                  />
                </div>
              )}
            </div>
          );
        }}
        chips={(v, set) => {
          const source = sourceOf(v);
          const gone = source !== CURRENT && !ready.some((s) => s.id === source);
          const auto = autoPool(v);
          const pool = poolOf(v);
          return [
            {
              id: "source",
              label: t("vmSideCreate.clone.source"),
              value: gone ? t("vmSideCreate.clone.goneOption") : sourceText(source),
              why: v.source === null ? t("vmSideCreate.clone.why.current") : undefined,
              field: (
                <Field
                  id="clone-source"
                  label={t("vmSideCreate.clone.source")}
                  help={t("vmSideCreate.clone.help.source")}
                >
                  {(a11y) => (
                    <NativeSelect
                      id="clone-source"
                      className="w-full"
                      value={source}
                      // 주소는 NIC 순번별이다: 원본(스냅샷)의 NIC가 다르면 다른 NIC에 가지 않게 비운다(리뷰 1 #11).
                      onChange={(e) => set({ source: e.target.value, ips: [] })}
                      {...a11y}
                    >
                      <NativeSelectOption value={CURRENT}>
                        {t("vmSideCreate.clone.current")}
                      </NativeSelectOption>
                      {gone && (
                        <NativeSelectOption value={source}>
                          {t("vmSideCreate.clone.goneOption")}
                        </NativeSelectOption>
                      )}
                      {ready.map((s) => (
                        <NativeSelectOption key={s.id} value={s.id}>
                          {t("vmSideCreate.clone.snapshot", { name: s.spec.name })}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
              ),
            },
            {
              id: "pool",
              label: t("vmSideCreate.clone.pool"),
              value: pool === "" ? t("vmSideCreate.clone.samePool") : pool,
              why: v.pool === null && auto ? auto.why : undefined,
              field: (
                <Field
                  id="clone-pool"
                  label={t("vmSideCreate.clone.pool")}
                  help={t("vmSideCreate.clone.help.pool")}
                >
                  {(a11y) => (
                    <NativeSelect
                      id="clone-pool"
                      className="w-full"
                      value={pool}
                      onChange={(e) => set({ pool: e.target.value })}
                      {...a11y}
                    >
                      <NativeSelectOption value="">
                        {t("vmSideCreate.clone.samePool")}
                      </NativeSelectOption>
                      {usable.map((p) => (
                        <NativeSelectOption key={p.id} value={p.name}>
                          {p.name}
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
          if (!snapshots.isSuccess) {
            // 스냅샷 목록을 읽어야 원본을 고를 수 있다.
            return t("vmSideCreate.clone.loading");
          }
          const why = blocked(v);
          if (why) {
            return why;
          }
          const names = namesOf(v);
          if (names.length === 0) {
            return t("vmSideCreate.clone.errors.count");
          }
          if (!names.every(validName)) {
            return t("forms.name");
          }
          if (names.some((n) => taken.includes(n))) {
            return t("vmSideCreate.clone.errors.exists");
          }
          const errors: Record<string, string> = {};
          ipsOf(v, errors);
          const first = Object.values(errors)[0];
          return first ? t(first) : null;
        }}
        onMore={more ? undefined : () => setMore(true)}
        onCreate={async (v) => {
          const spec = specOf(v);
          const [name = v.name, ...more] = namesOf(v);
          let task;
          try {
            task = await call(
              api.POST("/vms/{key}/clone", {
                params: { path: { key: vm.id } },
                body: cloneRequest(
                  { name, more, source: sourceOf(v), pool: poolOf(v), ips: ipsOf(v, {}) },
                  cpuOverride(v.cpu, cpuOf(spec)),
                  numaOverride(v.numa, numaFrom(spec)),
                ),
              }),
            );
          } catch (err) {
            // 일반 번역은 업로드의 "접속한 노드"를 말한다. 복제는 VM이 있는 노드에서 돈다.
            if (err instanceof ApiError && err.code === "pool_not_on_node") {
              throw new Error(t("vmSideCreate.clone.errors.poolNotOnNode"), { cause: err });
            }
            // 카드를 연 사이 그 노드에서 풀이 준비되지 않게 됐다.
            if (err instanceof ApiError && err.code === "pool_unavailable") {
              throw new Error(t("vmSideCreate.clone.errors.poolUnavailable"), { cause: err });
            }
            throw err;
          }
          trackTask(
            task,
            t("vmSideCreate.clone.op", { vm: vm.name, name: namesText([name, ...more]) }),
          );
          onClose();
        }}
      />
    </div>
  );
}
