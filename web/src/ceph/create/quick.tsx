// Ceph 상태 화면의 빠른 카드(만들기 개편 CX-11, 설계 §10 줄 48·49 — 동작 단추에 붙음): 모니터·매니저(노드 하나), OSD(한 노드의
// 디스크 여럿 — 지울 디스크는 장치 이름을 쳐야), 풀(이름 자동·복제 수 자동 칩), 클라이언트 꾸러미(데몬 없는 노드 모두). 요청은 옛
// 대화상자 그대로(`POST /ceph/mons|mgrs {node}`, `/ceph/osds {node, device, wipe}` 디스크마다, `/ceph/pools {name, size, pool?}`,
// `/ceph/clients {node}` 노드마다).
import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useRef } from "react";
import { useTranslation } from "react-i18next";

import { api, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { CephView, Node, OsdReport } from "@/api/types";
import {
  CEPH_KEY,
  cephRoles,
  confirmWipe,
  DEFAULT_POLICY,
  defaultSize,
  deviceClasses,
  EC_CHOICES,
  MAX_MONS,
  monWarning,
  type PoolEstimate,
  poolEstimate,
  topologyDomains,
  type PoolDomain,
  type PoolPolicyForm,
  sizeWarning,
} from "@/ceph/ceph";
import { DiskPicks, type OsdPick } from "@/ceph/create/setup";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate, type QuickChip } from "@/composer/QuickCreate";
import { formatBytes } from "@/lib/format";
import { uniqueName } from "@/composer/suggest";
import type { NodeDisk } from "@/api/types";
import { cephNameError } from "@/storage/pools";
import { trackTask } from "@/tasks/tasks";
import { validName } from "@/vms/form";

const CARD = "border-0 p-0 shadow-none";

/** 노드 고르기 칸(꺼진 노드는 까닭과 함께 흐림) */
function NodeSelect({
  id,
  label,
  help,
  nodes,
  value,
  onChange,
}: {
  id: string;
  label: string;
  help?: string;
  nodes: readonly Node[];
  value: string;
  onChange(node: string): void;
}) {
  const { t } = useTranslation();
  return (
    <Field id={id} label={label} help={help}>
      {(a11y) => (
        <NativeSelect
          id={id}
          className="w-full"
          value={value}
          onChange={(e) => onChange(e.target.value)}
          {...a11y}
        >
          {nodes.map((n) => (
            <NativeSelectOption key={n.id} value={n.id} disabled={!n.status.online}>
              {n.status.online ? n.name : t("ceph.offlineNode", { name: n.name })}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
}

/** 모니터·매니저·MDS 더하기: 그 역할이 없는 노드 하나(첫 켜진 노드 자동) */
export function MonCard({
  ceph,
  role,
  onClose,
}: {
  ceph: CephView;
  role: "mon" | "mgr" | "mds";
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const has = (id: string) => cephRoles(ceph, id).includes(role);
  const choices = (nodes.data ?? []).filter((n) => !n.spec.witness && !has(n.id));
  const full = role === "mon" && ceph.mons.length >= MAX_MONS;
  const warning = role === "mon" ? monWarning(ceph.mons.length + 1) : null;
  const title = t(`setupCreate.ceph.${role}.title`);
  const description = (
    <p className="text-xs text-muted-foreground">{t(`setupCreate.ceph.${role}.description`)}</p>
  );
  if (full || choices.length === 0) {
    return (
      <div className="flex flex-col gap-3">
        {description}
        <p role="status" className="text-sm text-muted-foreground">
          {full ? t("ceph.mon.limit", { n: MAX_MONS }) : t("ceph.noNodes")}
        </p>
      </div>
    );
  }
  return (
    <QuickCreate<{ node: string }>
      title={title}
      openLabel={title}
      open
      onOpenChange={(o) => !o && onClose()}
      className={CARD}
      initial={() => ({ node: choices.find((n) => n.status.online)?.id ?? "" })}
      fields={(v, set) => (
        <div className="flex flex-col gap-3">
          {description}
          <NodeSelect
            id="ceph-role-node"
            label={t("common.node")}
            help={t(`setupCreate.ceph.${role}.nodeHint`)}
            nodes={choices}
            value={v.node}
            onChange={(node) => set({ node })}
          />
          {warning && <p className="text-xs text-warning-fg">{t(warning)}</p>}
        </div>
      )}
      problem={(v) => (v.node === "" ? t("ceph.noNodes") : null)}
      onCreate={async (v) => {
        const target = choices.find((n) => n.id === v.node)!;
        const task = await call(
          api.POST(({ mon: "/ceph/mons", mgr: "/ceph/mgrs", mds: "/ceph/mds" } as const)[role], {
            body: { node: target.id },
          }),
        );
        trackTask(task, t(`tasks.op.ceph-${role}-add`, { node: target.name }));
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        onClose();
      }}
    />
  );
}

/** OSD 더하기: 한 노드의 디스크 여럿(지울 디스크는 장치 이름을 쳐야) — 디스크마다 Task 하나 */
export function OsdCard({ onClose }: { onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  // 이미 보낸 디스크(중간에 실패한 뒤 다시 만들면 건너뜀)
  const posted = useRef(new Set<string>());
  const choices = (nodes.data ?? []).filter((n) => !n.spec.witness && n.status.online);
  const title = t("setupCreate.ceph.osd.title");
  if (choices.length === 0) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("ceph.noNodes")}
      </p>
    );
  }
  const unconfirmed = (picks: OsdPick[]) =>
    picks.find((d) => d.wipe && !confirmWipe({ path: d.path, by_id: d.byId } as NodeDisk, d.typed));
  return (
    <QuickCreate<{ node: string; picks: OsdPick[] }>
      title={title}
      openLabel={title}
      open
      onOpenChange={(o) => !o && onClose()}
      className={CARD}
      initial={() => ({ node: choices[0]!.id, picks: [] })}
      fields={(v, set) => {
        const node = choices.find((n) => n.id === v.node) ?? choices[0]!;
        return (
          <div className="flex flex-col gap-3">
            <p className="text-xs text-muted-foreground">{t("setupCreate.ceph.osd.description")}</p>
            <NodeSelect
              id="ceph-osd-node"
              label={t("common.node")}
              help={t("setupCreate.ceph.osd.nodeHint")}
              nodes={choices}
              value={v.node}
              onChange={(id) => set({ node: id, picks: [] })}
            />
            <DiskPicks node={node} picks={v.picks} onChange={(picks) => set({ picks })} />
          </div>
        );
      }}
      problem={(v) => {
        if (v.picks.length === 0) {
          return t("setupCreate.ceph.osd.none");
        }
        const d = unconfirmed(v.picks);
        return d ? t("setupCreate.ceph.wipeUnconfirmed", { device: d.path }) : null;
      }}
      onCreate={async (v) => {
        const target = choices.find((n) => n.id === v.node)!;
        // 디스크마다 하나씩(OSD Task는 함께 돌 수 있다). 실패하면 거기서 멈추고 오류를 보인다 — 다시 누르면 보낸 것은 건너뛴다.
        for (const d of v.picks) {
          const key = `${target.id}:${d.path}`;
          if (posted.current.has(key)) {
            continue;
          }
          const task = await call(
            api.POST("/ceph/osds", { body: { node: target.id, device: d.device, wipe: d.wipe } }),
          );
          posted.current.add(key);
          trackTask(task, t("tasks.op.ceph-osd-add", { node: target.name, device: d.path }));
        }
        posted.current.clear();
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        onClose();
      }}
    />
  );
}

/** 사본을 두는 법: 복제 수(null이면 자동)와 저장 정책. Ceph 풀과 파일 시스템 카드가 함께 쓴다. */
interface CopiesForm {
  size: number | null;
  /** 사본 하나뿐임을 알고 고름 */
  single: boolean;
  /** 저장 정책(계획 130-4) */
  policy: PoolPolicyForm;
  /** 장애 영역 OSD(한 노드에 다 둘 수 있음)를 알고 고름 */
  osdOk: boolean;
}

const COPIES: CopiesForm = { size: null, single: false, policy: DEFAULT_POLICY, osdOk: false };

/** 지금 읽은 OSD(쓸 수 있는 용량·견디는 장애 셈, 계획 130-4)와 OSD가 up인 호스트 수. 모르면 셈을 보이지 않는다. */
interface Places {
  hosts: number | undefined;
  osds?: OsdReport[];
}

/** 고른 복제 수. 자동이면 고른 정책의 자리 수(모르면 OSD가 up인 호스트 수)로 정한다. */
function copies(v: CopiesForm, { hosts, osds }: Places): number {
  return v.size ?? defaultSize(osds ? poolEstimate(osds, 1, v.policy).places : (hosts ?? 3));
}

/** 복제 수·장애 영역의 경고와 확인 칸, 쓸 수 있는 용량 셈 */
function CopiesNotes({
  v,
  set,
  places,
}: {
  v: CopiesForm;
  set(patch: Partial<CopiesForm>): void;
  places: Places;
}) {
  const { t } = useTranslation();
  const size = copies(v, places);
  const warning = v.policy.ec ? null : sizeWarning(size);
  const estimate = places.osds ? poolEstimate(places.osds, size, v.policy) : null;
  return (
    <>
      {warning && <p className="text-xs text-warning-fg">{t(warning)}</p>}
      {estimate && <PoolEstimateText estimate={estimate} domain={v.policy.domain} />}
      {v.policy.domain === "osd" && (
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={v.osdOk}
            onChange={(e) => set({ osdOk: e.target.checked })}
          />
          {t("ceph.policy.osdConfirm")}
        </label>
      )}
      {!v.policy.ec && size === 1 && (
        <label className="flex items-center gap-2 text-sm">
          <input
            id="ceph-pool-single"
            type="checkbox"
            checked={v.single}
            onChange={(e) => set({ single: e.target.checked })}
          />
          {t("setupCreate.ceph.singleConfirm")}
        </label>
      )}
    </>
  );
}

/** 장치 종류·장애 영역·복제 수 칩(칸 id는 `<id>-class` 꼴) */
function copiesChips(
  t: TFunction,
  id: string,
  v: CopiesForm,
  set: (patch: Partial<CopiesForm>) => void,
  places: Places,
): QuickChip[] {
  const { hosts, osds = [] } = places;
  return [
    {
      id: "class",
      label: t("ceph.policy.deviceClass"),
      value: v.policy.deviceClass || t("ceph.policy.anyClass"),
      field: (
        <Field id={`${id}-class`} label={t("ceph.policy.deviceClass")}>
          {(a11y) => (
            <NativeSelect
              id={`${id}-class`}
              value={v.policy.deviceClass}
              onChange={(e) =>
                set({ policy: { ...v.policy, deviceClass: e.target.value }, size: null })
              }
              {...a11y}
            >
              <NativeSelectOption value="">{t("ceph.policy.anyClass")}</NativeSelectOption>
              {deviceClasses(osds).map((c) => (
                <NativeSelectOption key={c} value={c}>
                  {c}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      ),
    },
    {
      id: "domain",
      label: t("ceph.policy.domain"),
      value: t(`ceph.policy.domains.${v.policy.domain}`),
      field: (
        <Field id={`${id}-domain`} label={t("ceph.policy.domain")}>
          {(a11y) => (
            <NativeSelect
              id={`${id}-domain`}
              value={v.policy.domain}
              onChange={(e) =>
                set({
                  policy: { ...v.policy, domain: e.target.value as PoolDomain },
                  size: null,
                })
              }
              {...a11y}
            >
              {(["host", "osd", ...topologyDomains(osds)] as PoolDomain[]).map((d) => (
                <NativeSelectOption key={d} value={d}>
                  {t(`ceph.policy.domains.${d}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      ),
    },
    {
      id: "size",
      label: t("setupCreate.ceph.size"),
      value: String(copies(v, places)),
      why:
        v.size === null
          ? hosts === undefined
            ? t("setupCreate.ceph.sizeWhyUnknown")
            : t("setupCreate.ceph.sizeHint", { hosts })
          : undefined,
      field: (
        <Field id={`${id}-size`} label={t("setupCreate.ceph.size")} info="ceph.poolSize">
          {(a11y) => (
            <NativeSelect
              id={`${id}-size`}
              value={copies(v, places)}
              onChange={(e) => set({ size: Number(e.target.value), single: false })}
              {...a11y}
            >
              {[1, 2, 3].map((n) => (
                <NativeSelectOption key={n} value={n}>
                  {n}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      ),
    },
  ];
}

/** 복제 수·장애 영역 때문에 만들 수 없는 까닭 */
function copiesProblem(t: TFunction, v: CopiesForm, places: Places): string | null {
  const size = copies(v, places);
  if (places.osds) {
    const e = poolEstimate(places.osds, size, v.policy);
    if (e.places < e.needed) {
      return t("ceph.policy.notEnough", { needed: e.needed, places: e.places });
    }
  }
  if (v.policy.domain === "osd" && !v.osdOk) {
    return t("ceph.policy.osdConfirmNeeded");
  }
  return !v.policy.ec && size === 1 && !v.single ? t("setupCreate.ceph.singleNeeded") : null;
}

/** 요청의 `policy`(기본값은 보내지 않음) */
const policyBody = ({ ec, deviceClass, domain }: PoolPolicyForm) => ({
  ...(ec && { ec }),
  ...(deviceClass !== "" && { device_class: deviceClass }),
  ...(domain !== "host" && { failure_domain: domain }),
});

interface PoolForm extends CopiesForm {
  name: string;
  pool: string;
}

/** Ceph 풀: 이름 `ceph`(겹치지 않게), 복제 수는 min(3, OSD가 up인 호스트) "자동" 칩, 1은 확인해야 */
export function PoolCard({
  hosts,
  osds,
  onClose,
}: {
  hosts: number | undefined;
  /** 지금 읽은 OSD(쓸 수 있는 용량·견디는 장애 셈, 계획 130-4). 모르면 셈을 보이지 않는다. */
  osds?: OsdReport[];
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const pools = useList("storage-pool");
  const taken = (pools.data ?? []).map((p) => p.name);
  const title = t("setupCreate.ceph.poolCard.title");
  const places = { hosts, osds };
  // 있는 풀 이름을 안 뒤에 이름을 정한다.
  if (!pools.data) {
    return null;
  }
  return (
    <QuickCreate<PoolForm>
      title={title}
      openLabel={title}
      open
      onOpenChange={(o) => !o && onClose()}
      className={CARD}
      initial={() => ({
        ...COPIES,
        name: uniqueName("ceph", taken),
        pool: "",
      })}
      fields={(v, set) => {
        return (
          <div className="flex flex-col gap-3">
            <p className="text-xs text-muted-foreground">
              {t("setupCreate.ceph.poolCard.description")}
            </p>
            <Field
              id="ceph-pool-name"
              label={t("common.name")}
              help={t("setupCreate.ceph.poolNameHint")}
            >
              {(a11y) => (
                <Input
                  id="ceph-pool-name"
                  autoComplete="off"
                  value={v.name}
                  onChange={(e) => set({ name: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <CopiesNotes v={v} set={set} places={places} />
          </div>
        );
      }}
      chips={(v, set) =>
        [
          {
            id: "layout",
            label: t("ceph.policy.layout"),
            value: v.policy.ec
              ? t("ceph.policy.ec", { k: v.policy.ec.k, m: v.policy.ec.m })
              : t("ceph.policy.replicated"),
            field: (
              <Field id="ceph-pool-layout" label={t("ceph.policy.layout")} info="ceph.poolLayout">
                {(a11y) => (
                  <NativeSelect
                    id="ceph-pool-layout"
                    value={v.policy.ec ? `${v.policy.ec.k}+${v.policy.ec.m}` : "replicated"}
                    onChange={(e) => {
                      const choice = EC_CHOICES.find((c) => `${c.k}+${c.m}` === e.target.value);
                      set({
                        policy: { ...v.policy, ec: choice ? { k: choice.k, m: choice.m } : null },
                        single: false,
                      });
                    }}
                    {...a11y}
                  >
                    <NativeSelectOption value="replicated">
                      {t("ceph.policy.replicated")}
                    </NativeSelectOption>
                    {EC_CHOICES.map((c) => (
                      <NativeSelectOption key={`${c.k}+${c.m}`} value={`${c.k}+${c.m}`}>
                        {t("ceph.policy.ec", { k: c.k, m: c.m })}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            ),
          },
          ...copiesChips(t, "ceph-pool", v, set, places),
          {
            id: "pool",
            label: t("setupCreate.ceph.cephPool"),
            value: v.pool || v.name,
            why: v.pool === "" ? t("setupCreate.ceph.cephPoolHint") : undefined,
            field: (
              <Field id="ceph-pool-pool" label={t("setupCreate.ceph.cephPool")}>
                {(a11y) => (
                  <Input
                    id="ceph-pool-pool"
                    placeholder={v.name}
                    value={v.pool}
                    onChange={(e) => set({ pool: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            ),
          },
        ].filter((chip) => !(chip.id === "size" && v.policy.ec))
      }
      problem={(v) => {
        if (!validName(v.name)) {
          return t("forms.name");
        }
        const bad = v.pool === "" ? undefined : cephNameError(v.pool);
        if (bad) {
          return t(bad);
        }
        return copiesProblem(t, v, places);
      }}
      onCreate={async (v) => {
        const size = copies(v, places);
        const { ec } = v.policy;
        const policy = policyBody(v.policy);
        const task = await call(
          api.POST("/ceph/pools", {
            body: {
              name: v.name,
              // 이레이저 코딩은 서버가 메타 풀의 복제 수를 고른다.
              ...(!ec && { size }),
              ...(v.pool !== "" && { pool: v.pool }),
              ...(Object.keys(policy).length > 0 && { policy }),
            },
          }),
        );
        trackTask(
          task,
          t("tasks.op.ceph-pool-create", { name: v.name, pool: v.pool || v.name, size }),
        );
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        onClose();
      }}
    />
  );
}

/** 파일 시스템 이름의 최대 글자 수: Ceph 풀 이름(63자까지) `{이름}-meta`·`{이름}-data`에 들어가야 한다. */
const FS_NAME_MAX = 58;

interface FsForm extends CopiesForm {
  name: string;
  /** MDS를 더할 노드. 비면 서버가 여유 메모리가 많은 노드 둘을 고른다. */
  mds: string[];
}

/** CephFS 파일 시스템(계획 194): MDS를 더하고, 파일 시스템을 만들고, 스토리지 풀로 등록하는 Task 하나 */
export function FsCard({
  ceph,
  hosts,
  osds,
  onClose,
}: {
  ceph: CephView;
  hosts: number | undefined;
  osds?: OsdReport[];
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const title = t("setupCreate.ceph.fsCard.title");
  const places = { hosts, osds };
  const running = ceph.mds ?? [];
  const choices = (nodes.data ?? []).filter(
    (n) => !n.spec.witness && n.status.online && !n.spec.maintenance,
  );
  const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name ?? id;
  if (!pools.data || !nodes.data) {
    return null;
  }
  const taken = pools.data.map((p) => p.name);
  return (
    <QuickCreate<FsForm>
      title={title}
      openLabel={title}
      open
      onOpenChange={(o) => !o && onClose()}
      className={CARD}
      // 만들다 멈춘 이름이 있으면 그 이름으로 이어서 한다.
      initial={() => ({ ...COPIES, name: ceph.fs ?? uniqueName("files", taken), mds: [] })}
      fields={(v, set) => {
        const servers = running.length || Math.min(2, v.mds.length || choices.length);
        return (
          <div className="flex flex-col gap-3">
            <p className="text-xs text-muted-foreground">
              {t("setupCreate.ceph.fsCard.description")}
            </p>
            <Field
              id="ceph-fs-name"
              label={t("common.name")}
              help={t("setupCreate.ceph.fsCard.nameHint")}
            >
              {(a11y) => (
                <Input
                  id="ceph-fs-name"
                  autoComplete="off"
                  value={v.name}
                  onChange={(e) => set({ name: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            {servers === 1 && (
              <p className="text-xs text-warning-fg">{t("setupCreate.ceph.fsCard.oneMds")}</p>
            )}
            <CopiesNotes v={v} set={set} places={places} />
          </div>
        );
      }}
      chips={(v, set) => [
        ...(running.length > 0
          ? []
          : [
              {
                id: "mds",
                label: t("ceph.mds.title"),
                value:
                  v.mds.length > 0
                    ? v.mds.map(nodeName).join(", ")
                    : t("setupCreate.ceph.fsCard.mdsAuto"),
                why: v.mds.length === 0 ? t("setupCreate.ceph.fsCard.mdsWhy") : undefined,
                field: (
                  <fieldset className="flex flex-col gap-1.5">
                    <legend className="mb-1 text-sm font-medium">{t("ceph.mds.title")}</legend>
                    {choices.map((n) => (
                      <label key={n.id} className="flex items-center gap-2 text-sm">
                        <input
                          type="checkbox"
                          checked={v.mds.includes(n.id)}
                          onChange={(e) =>
                            set({
                              mds: e.target.checked
                                ? [...v.mds, n.id]
                                : v.mds.filter((id) => id !== n.id),
                            })
                          }
                        />
                        {n.name}
                      </label>
                    ))}
                  </fieldset>
                ),
              },
            ]),
        ...copiesChips(t, "ceph-fs", v, set, places),
      ]}
      problem={(v) => {
        if (!validName(v.name)) {
          return t("forms.name");
        }
        if (v.name.length > FS_NAME_MAX) {
          return t("setupCreate.ceph.fsCard.nameTooLong", { max: FS_NAME_MAX });
        }
        if (running.length === 0 && choices.length === 0) {
          return t("ceph.noNodes");
        }
        return copiesProblem(t, v, places);
      }}
      onCreate={async (v) => {
        const size = copies(v, places);
        const policy = policyBody(v.policy);
        const task = await call(
          api.POST("/ceph/fs", {
            body: {
              name: v.name,
              size,
              ...(v.mds.length > 0 && { mds: v.mds }),
              ...(Object.keys(policy).length > 0 && { policy }),
            },
          }),
        );
        trackTask(task, t("tasks.op.ceph-fs-create", { name: v.name, size }));
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        onClose();
      }}
    />
  );
}

/** 클라이언트 꾸러미: 데몬 없는 켜진 노드 모두(빼기 됨) — 노드마다 Task 하나 */
export function ClientsCard({ ceph, onClose }: { ceph: CephView; onClose(): void }) {
  const { t } = useTranslation();
  const nodes = useList("node");
  const posted = useRef(new Set<string>());
  const choices = (nodes.data ?? []).filter(
    (n) => !n.spec.witness && n.status.online && cephRoles(ceph, n.id).length === 0,
  );
  const title = t("setupCreate.ceph.clients.title");
  const description = (
    <p className="text-xs text-muted-foreground">{t("setupCreate.ceph.clients.description")}</p>
  );
  if (choices.length === 0) {
    return (
      <div className="flex flex-col gap-3">
        {description}
        <p role="status" className="text-sm text-muted-foreground">
          {t("setupCreate.ceph.clients.none")}
        </p>
      </div>
    );
  }
  return (
    <QuickCreate<{ skipped: string[] }>
      title={title}
      openLabel={title}
      open
      onOpenChange={(o) => !o && onClose()}
      className={CARD}
      initial={() => ({ skipped: [] })}
      fields={(v, set) => (
        <div className="flex flex-col gap-3">
          {description}
          <fieldset className="flex flex-col gap-1.5">
            <legend className="mb-1 text-sm font-medium">
              {t("setupCreate.ceph.clients.nodes")}
            </legend>
            {choices.map((n) => (
              <label key={n.id} className="flex items-center gap-2 text-sm">
                <input
                  type="checkbox"
                  checked={!v.skipped.includes(n.id)}
                  onChange={(e) =>
                    set({
                      skipped: e.target.checked
                        ? v.skipped.filter((id) => id !== n.id)
                        : [...v.skipped, n.id],
                    })
                  }
                />
                {n.name}
              </label>
            ))}
          </fieldset>
        </div>
      )}
      problem={(v) =>
        choices.every((n) => v.skipped.includes(n.id)) ? t("setupCreate.ceph.clients.pick") : null
      }
      onCreate={async (v) => {
        // 하나가 실패하면 거기서 멈추고 그 오류를 보인다 — 다시 누르면 이미 시작한 노드는 건너뛴다.
        for (const node of choices.filter((n) => !v.skipped.includes(n.id))) {
          if (posted.current.has(node.id)) {
            continue;
          }
          const task = await call(api.POST("/ceph/clients", { body: { node: node.id } }));
          posted.current.add(node.id);
          trackTask(task, t("tasks.op.ceph-client-install", { node: node.name }));
        }
        posted.current.clear();
        onClose();
      }}
    />
  );
}

/** 풀 셈(계획 130-4): 쓸 수 있는 용량과 견디는 노드 장애 수 */
function PoolEstimateText({
  estimate,
  domain,
}: {
  estimate: PoolEstimate;
  domain: PoolPolicyForm["domain"];
}) {
  const { t } = useTranslation();
  return (
    <div role="status" className="flex flex-col gap-0.5 text-xs text-muted-foreground">
      <p>{t("ceph.policy.usable", { size: formatBytes(estimate.usableBytes) })}</p>
      <p className={domain === "osd" || estimate.durable === 0 ? "text-warning-fg" : undefined}>
        {domain === "osd"
          ? t("ceph.policy.osdDomain")
          : domain === "host"
            ? t("ceph.policy.tolerates", { serving: estimate.serving, durable: estimate.durable })
            : t("ceph.policy.toleratesIn", {
                domain: t(`ceph.policy.domains.${domain}`),
                serving: estimate.serving,
                durable: estimate.durable,
              })}
      </p>
    </div>
  );
}
