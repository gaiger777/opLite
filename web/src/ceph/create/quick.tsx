// Ceph 상태 화면의 빠른 카드(만들기 개편 CX-11, 설계 §10 줄 48·49 — 동작 단추에 붙음): 모니터·매니저(노드 하나), OSD(한 노드의
// 디스크 여럿 — 지울 디스크는 장치 이름을 쳐야), 풀(이름 자동·복제 수 자동 칩), 클라이언트 꾸러미(데몬 없는 노드 모두). 요청은 옛
// 대화상자 그대로(`POST /ceph/mons|mgrs {node}`, `/ceph/osds {node, device, wipe}` 디스크마다, `/ceph/pools {name, size, pool?}`,
// `/ceph/clients {node}` 노드마다).
import { useQueryClient } from "@tanstack/react-query";
import { useRef } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { CephView, Node } from "@/api/types";
import {
  CEPH_KEY,
  cephRoles,
  confirmWipe,
  defaultSize,
  MAX_MONS,
  monWarning,
  sizeWarning,
} from "@/ceph/ceph";
import { DiskPicks, type OsdPick } from "@/ceph/create/setup";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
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

/** 모니터·매니저 더하기: 그 역할이 없는 노드 하나(첫 켜진 노드 자동) */
export function MonCard({
  ceph,
  role,
  onClose,
}: {
  ceph: CephView;
  role: "mon" | "mgr";
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const has = (id: string) =>
    role === "mon" ? ceph.mons.some((m) => m.node === id) : ceph.mgrs.includes(id);
  const choices = (nodes.data ?? []).filter((n) => !n.spec.witness && !has(n.id));
  const full = role === "mon" && ceph.mons.length >= MAX_MONS;
  const warning = role === "mon" ? monWarning(ceph.mons.length + 1) : null;
  const title = t(`setupCreate.ceph.${role}.title`);
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t(`setupCreate.ceph.${role}.description`)}</p>
      {full ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("ceph.mon.limit", { n: MAX_MONS })}
        </p>
      ) : choices.length === 0 ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("ceph.noNodes")}
        </p>
      ) : (
        <QuickCreate<{ node: string }>
          title={title}
          openLabel={title}
          open
          onOpenChange={(o) => !o && onClose()}
          className={CARD}
          initial={() => ({ node: choices.find((n) => n.status.online)?.id ?? "" })}
          fields={(v, set) => (
            <>
              <NodeSelect
                id="ceph-role-node"
                label={t("common.node")}
                help={t(`setupCreate.ceph.${role}.nodeHint`)}
                nodes={choices}
                value={v.node}
                onChange={(node) => set({ node })}
              />
              {warning && <p className="basis-full text-xs text-warning-fg">{t(warning)}</p>}
            </>
          )}
          problem={(v) => (v.node === "" ? t("ceph.noNodes") : null)}
          onCreate={async (v) => {
            const target = choices.find((n) => n.id === v.node)!;
            const task = await call(
              api.POST(role === "mon" ? "/ceph/mons" : "/ceph/mgrs", { body: { node: target.id } }),
            );
            trackTask(task, t(`tasks.op.ceph-${role}-add`, { node: target.name }));
            await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
            onClose();
          }}
        />
      )}
    </div>
  );
}

/** OSD 더하기: 한 노드의 디스크 여럿(지울 디스크는 장치 이름을 쳐야) — 디스크마다 Task 하나 */
export function OsdCard({ onClose }: { onClose(): void }) {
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
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("setupCreate.ceph.osd.description")}</p>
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
            <>
              <NodeSelect
                id="ceph-osd-node"
                label={t("common.node")}
                help={t("setupCreate.ceph.osd.nodeHint")}
                nodes={choices}
                value={v.node}
                onChange={(id) => set({ node: id, picks: [] })}
              />
              <div className="basis-full">
                <DiskPicks node={node} picks={v.picks} onChange={(picks) => set({ picks })} />
              </div>
            </>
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
    </div>
  );
}

interface PoolForm {
  name: string;
  pool: string;
  size: number | null;
  single: boolean;
}

/** Ceph 풀: 이름 `ceph`(겹치지 않게), 복제 수는 min(3, OSD가 up인 호스트) "자동" 칩, 1은 확인해야 */
export function PoolCard({ hosts, onClose }: { hosts: number | undefined; onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const pools = useList("storage-pool");
  const taken = (pools.data ?? []).map((p) => p.name);
  const title = t("setupCreate.ceph.poolCard.title");
  const sizeOf = (v: PoolForm) => v.size ?? defaultSize(hosts ?? 3);
  // 있는 풀 이름을 안 뒤에 이름을 정한다.
  if (!pools.data) {
    return null;
  }
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("setupCreate.ceph.poolCard.description")}</p>
      <QuickCreate<PoolForm>
        title={title}
        openLabel={title}
        open
        onOpenChange={(o) => !o && onClose()}
        className={CARD}
        initial={() => ({ name: uniqueName("ceph", taken), pool: "", size: null, single: false })}
        fields={(v, set) => {
          const warning = sizeWarning(sizeOf(v));
          return (
            <>
              <Field id="ceph-pool-name" label={t("common.name")} help={t("setupCreate.ceph.poolNameHint")}>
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
              {warning && <p className="basis-full text-xs text-warning-fg">{t(warning)}</p>}
              {sizeOf(v) === 1 && (
                <label className="flex basis-full items-center gap-2 text-sm">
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
        }}
        chips={(v, set) => [
          {
            id: "size",
            label: t("setupCreate.ceph.size"),
            value: String(sizeOf(v)),
            why:
              v.size === null
                ? hosts === undefined
                  ? t("setupCreate.ceph.sizeWhyUnknown")
                  : t("setupCreate.ceph.sizeHint", { hosts })
                : undefined,
            field: (
              <Field id="ceph-pool-size" label={t("setupCreate.ceph.size")} info="ceph.poolSize">
                {(a11y) => (
                  <NativeSelect
                    id="ceph-pool-size"
                    value={sizeOf(v)}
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
        ]}
        problem={(v) => {
          if (!validName(v.name)) {
            return t("forms.name");
          }
          const bad = v.pool === "" ? undefined : cephNameError(v.pool);
          if (bad) {
            return t(bad);
          }
          return sizeOf(v) === 1 && !v.single ? t("setupCreate.ceph.singleNeeded") : null;
        }}
        onCreate={async (v) => {
          const size = sizeOf(v);
          const task = await call(
            api.POST("/ceph/pools", {
              body: { name: v.name, size, ...(v.pool !== "" && { pool: v.pool }) },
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
    </div>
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
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("setupCreate.ceph.clients.description")}</p>
      {choices.length === 0 ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("setupCreate.ceph.clients.none")}
        </p>
      ) : (
        <QuickCreate<{ skipped: string[] }>
          title={title}
          openLabel={title}
          open
          onOpenChange={(o) => !o && onClose()}
          className={CARD}
          initial={() => ({ skipped: [] })}
          fields={(v, set) => (
            <fieldset className="flex basis-full flex-col gap-1.5">
              <legend className="mb-1 text-sm font-medium">{t("setupCreate.ceph.clients.nodes")}</legend>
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
      )}
    </div>
  );
}
