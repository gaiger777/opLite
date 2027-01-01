import { useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { InfoButton } from "@/components/InfoButton";
import { useRows } from "@/components/Pager";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { AutoBand, AutoChassisLine, AutoSection } from "@/sdn/AutoCard";
import {
  autoRecord,
  callWarned,
  MAX_CENTRALS,
  nodeBlocker,
  SDN_KEY,
  sdnBuiltin,
  type SdnStray,
  type SdnView,
  sdnWarnings,
  useVoters,
} from "@/sdn/sdn";
import { ChassisChip, PHONE_HIDDEN, PHONE_NAME, RoleChip } from "@/sdn/chips";
import { LockdownCard } from "@/sdn/LockdownCard";
import { SdnAlertsCard } from "@/sdn/SdnAlertsCard";
import { stateHint } from "@/stateHints/stateHint";
import { trackTask } from "@/tasks/tasks";

/**
 * 설정된 SDN(OVN)의 상태: 경고 띠, 요약·동기화, 중앙 표, chassis 표. `admin`이면 고치는 단추를 보인다. 계획 92: 자동 관리면
 * 준비 전 위 띠와 "자동 관리" 구획, chassis 줄의 자동 기록(멈춘 세우기의 "다시"는 구획의 "지금 다시"가 한다).
 */
export function SdnStatusView({ sdn, admin }: { sdn: SdnView; admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const tasks = useList("task");
  const voters = useVoters();
  const warnings = sdnWarnings(sdn, nodes.data, voters);
  const [error, setError] = useState<string | null>(null);
  const sync = sdn.sync;
  const initNode = nodes.data?.find((n) => n.id === sdn.init_node);
  const initName = initNode?.name ?? sdn.init_node;
  const initGone = nodes.isSuccess && !initNode?.status.online;
  // 세우다 멈췄다: 도는 Task가 없거나, 첫 세우기 노드가 꺼졌거나 지워졌고 남은 Task가 모두 그 노드의 것이다(전원이 나간
  // 노드의 Task는 `running`으로 남는다 — 서버 `moved_init`·`check_busy`도 그 노드의 Task를 버려진 것으로 본다, 리뷰 2 웹
  // I-2). 아직 중앙이 없고 그 노드가 꺼졌으면 다른 노드로 옮길 수 있다. 켜져 있으면 그 노드에서 다시 한다.
  const onInitOnly =
    tasks.isSuccess &&
    sdn.tasks.every((id) => tasks.data.find((x) => x.id === id)?.spec.node === sdn.init_node);
  const stalled =
    admin &&
    sdn.phase !== "ready" &&
    !!sdn.init_node &&
    (sdn.tasks.length === 0 || (initGone && onInitOnly));
  const movable = stalled && sdn.centrals.length === 0 && initGone;
  const targets = [...(nodes.data ?? [])]
    .filter((n) => n.id !== sdn.init_node && nodeBlocker(n, true) === null)
    .sort((a, b) => a.name.localeCompare(b.name));
  const [moveTo, setMoveTo] = useState("");
  const builtin = sdnBuiltin(nodes.data);
  const target = moveTo || (targets[0]?.id ?? "");

  async function startInit(node: string, name: string | undefined) {
    setError(null);
    try {
      // 주소는 보내지 않는다: 같은 노드면 서버가 지난번 주소로, 옮기면 그 노드의 주소로 한다.
      const task = await call(api.POST("/sdn", { body: { node } }));
      trackTask(task, t("tasks.op.sdn-init", { node: name ?? node }));
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      await queryClient.invalidateQueries({ queryKey: SDN_KEY });
    }
  }

  return (
    <div className="flex flex-col gap-6">
      <AutoBand sdn={sdn} admin={admin} />
      {warnings.length > 0 && (
        <div role="alert" className="rounded-md border border-warning p-3 text-sm">
          <ul className="flex flex-col gap-1">
            {warnings.map((w) => (
              <li key={w.key}>{t(w.key, w.values)}</li>
            ))}
          </ul>
        </div>
      )}
      {/* 맨 위 상태 타일 한 줄(계획 85 진단 §3.5): 상태 · OVN 판 · 마지막 동기화 · 접근 잠금 */}
      <div data-sdn-tiles className="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <StateTile title={t("sdn.phase")}>
          <StatusChip
            tone={sdn.phase === "ready" ? "success" : "info"}
            busy={sdn.phase !== "ready"}
            hint={sdn.phase !== "ready" && stateHint("sdn.bootstrapping")}
          >
            {t(`sdn.phases.${sdn.phase ?? "bootstrapping"}`)}
          </StatusChip>
          {sdn.tasks.length > 0 && (
            <span className="text-xs text-muted-foreground">
              {t("sdn.running", { count: sdn.tasks.length })}
            </span>
          )}
        </StateTile>
        <StateTile title={t("sdn.release")}>
          <span className="text-sm font-medium">{sdn.release ?? "—"}</span>
        </StateTile>
        <StateTile title={t("sdn.sync.title")}>
          {!sync ? (
            <span className="text-sm">{t("sdn.sync.never")}</span>
          ) : (
            <>
              <Stamp time={new Date(sync.at * 1000)} className="text-sm font-medium" />
              <span
                className={cn(
                  "text-xs",
                  sync.hv_cfg >= sync.nb_cfg ? "text-muted-foreground" : "text-warning-fg",
                )}
              >
                {sync.hv_cfg >= sync.nb_cfg
                  ? t("sdn.sync.caughtUpShort")
                  : t("sdn.sync.behind", { hv: sync.hv_cfg, nb: sync.nb_cfg })}
              </span>
              {sync.error && <span className="text-xs text-destructive">{sync.error}</span>}
            </>
          )}
        </StateTile>
        <StateTile title={t("sdn.lockdown.title")}>
          <StatusChip
            tone={sdn.lockdown?.enabled ? "success" : "neutral"}
            hint={!sdn.lockdown?.enabled && stateHint("sdn.lockdownOff")}
          >
            {t(sdn.lockdown?.enabled ? "sdn.lockdown.on" : "sdn.lockdown.off")}
          </StatusChip>
        </StateTile>
      </div>
      {sdn.last_error && (
        <p role="alert" className="text-sm text-destructive">
          {t("sdn.lastError", { error: sdn.last_error })}
        </p>
      )}
      {stalled && (
        <div className="flex flex-col gap-2">
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
          {movable ? (
            <div className="flex flex-col gap-2">
              <p className="text-sm text-muted-foreground">
                {t("sdn.move.hint", { node: initName })}
              </p>
              {targets.length === 0 ? (
                <p className="text-sm text-muted-foreground">{t("sdn.noNodes")}</p>
              ) : (
                <div className="flex flex-wrap items-end gap-2">
                  <Field
                    id="sdn-move-node"
                    label={t("sdn.move.node")}
                    help={t("help.sdn.moveNode")}
                  >
                    {(a11y) => (
                      <NativeSelect
                        id="sdn-move-node"
                        value={target}
                        onChange={(e) => setMoveTo(e.target.value)}
                        {...a11y}
                      >
                        {targets.map((n) => (
                          <NativeSelectOption key={n.id} value={n.id}>
                            {n.name}
                          </NativeSelectOption>
                        ))}
                      </NativeSelect>
                    )}
                  </Field>
                  <Button
                    variant="outline"
                    disabled={target === ""}
                    onClick={() =>
                      void startInit(target, targets.find((n) => n.id === target)?.name)
                    }
                  >
                    {t("sdn.move.start")}
                  </Button>
                </div>
              )}
            </div>
          ) : (
            initNode?.status.online &&
            !sdn.auto && (
              <div>
                <Button variant="outline" onClick={() => void startInit(sdn.init_node!, initName)}>
                  {t("sdn.retryOn", { node: initName })}
                </Button>
              </div>
            )
          )}
        </div>
      )}
      <AutoSection sdn={sdn} admin={admin} builtin={builtin} />
      <StraysBand sdn={sdn} admin={admin} />
      <CentralsTable sdn={sdn} admin={admin} />
      <Section
        title={t("sdn.chassis.title")}
        description={t("help.sdn.chassis")}
        actions={
          <InfoButton
            topic="sdn.chassis"
            label={t("sdn.chassis.title")}
            line={t("help.sdn.chassis")}
          />
        }
      >
        <ChassisTable sdn={sdn} admin={admin} />
      </Section>
      {/* 계획 67: OVN 접근 잠금(§10.5)과 "SDN 경보 켜기"(§11) */}
      {(sdn.phase === "ready" || sdn.lockdown) && <LockdownCard sdn={sdn} admin={admin} />}
      <SdnAlertsCard />
    </div>
  );
}

/** 맨 위 상태 타일 하나: 이름(작게) + 값 */
function StateTile({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <Card role="group" aria-label={title} className="min-w-0 gap-1 px-3.5 py-3">
      <span className="text-xs text-muted-foreground">{title}</span>
      <div className="flex min-w-0 flex-col items-start gap-0.5">{children}</div>
    </Card>
  );
}

function CentralsTable({ sdn, admin }: { sdn: SdnView; admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<SdnView["centrals"][number] | null>(null);
  const ready = sdn.phase === "ready";
  const busy = sdn.tasks.length > 0;
  const write = admin && ready;

  return (
    <Section
      title={t("sdn.centrals.title")}
      description={t("sdn.centrals.hint")}
      actions={
        <>
          <InfoButton
            topic="sdn.centrals"
            label={t("sdn.centrals.title")}
            line={t("sdn.centrals.hint")}
          />
          {write && (
            <Button
              variant="outline"
              size="sm"
              disabled={busy || sdn.centrals.length >= MAX_CENTRALS}
              onClick={() => setAdding(true)}
            >
              <Plus />
              {t("sdn.centrals.add")}
            </Button>
          )}
        </>
      }
    >
      <Table aria-label={t("sdn.centrals.title")}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("common.node")}</TableHead>
            <TableHead className={PHONE_HIDDEN}>{t("sdn.centrals.address")}</TableHead>
            <TableHead>{t("sdn.centrals.nb")}</TableHead>
            <TableHead className={PHONE_HIDDEN}>{t("sdn.centrals.sb")}</TableHead>
            <TableHead className={PHONE_HIDDEN}>{t("sdn.centrals.northd")}</TableHead>
            {write && (
              <TableHead>
                <span className="sr-only">{t("vms.actions")}</span>
              </TableHead>
            )}
          </TableRow>
        </TableHeader>
        <TableBody>
          {sdn.centrals.length === 0 && (
            <TableRow>
              <TableCell colSpan={write ? 6 : 5} className="text-muted-foreground">
                {t("sdn.centrals.none")}
              </TableCell>
            </TableRow>
          )}
          {sdn.centrals.map((c) => (
            <TableRow key={c.node}>
              <TableCell className={cn("font-medium", PHONE_NAME)}>{c.name}</TableCell>
              <TableCell className={cn("font-mono text-xs", PHONE_HIDDEN)}>{c.address}</TableCell>
              <TableCell>
                <RoleChip role={c.health?.nb} />
              </TableCell>
              <TableCell className={PHONE_HIDDEN}>
                <RoleChip role={c.health?.sb} />
              </TableCell>
              <TableCell className={PHONE_HIDDEN}>
                {c.health
                  ? t(c.health.northd_active ? "sdn.centrals.active" : "sdn.centrals.standby")
                  : "—"}
              </TableCell>
              {write && (
                <TableCell className="text-right">
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t("sdn.centrals.removeNamed", { name: c.name })}
                    // 마지막 중앙은 뺄 수 없다(서버 409 sdn_last_central).
                    disabled={busy || sdn.centrals.length <= 1}
                    onClick={() => setRemoving(c)}
                  >
                    <Trash2 />
                  </Button>
                </TableCell>
              )}
            </TableRow>
          ))}
        </TableBody>
      </Table>
      {adding && <AddCentralDialog sdn={sdn} onClose={() => setAdding(false)} />}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("sdn.centrals.removeTitle", { name: removing?.name })}
        description={t("sdn.centrals.removeDescription")}
        confirmLabel={t("sdn.centrals.remove")}
        onConfirm={async () => {
          const c = removing!;
          const { data, warning } = await callWarned(
            api.DELETE("/sdn/centrals/{node}", { params: { path: { node: c.node } } }),
          );
          trackTask(data, t("tasks.op.sdn-central-remove", { node: c.name }));
          if (warning) {
            toast.warning(warning);
          }
          await queryClient.invalidateQueries({ queryKey: SDN_KEY });
        }}
      />
    </Section>
  );
}

/**
 * 중앙 목록 밖에서 OVN 중앙 DB를 가진 노드(끝나지 않은 중앙 더하기가 남긴 멤버)와 클러스터에서 지웠지만 OVN Raft에서 아직
 * 내쫓지 않은 노드(`GET /sdn`의 `strays` — 리뷰 2 웹 I-3). 정족수 여유를 깎으므로 경고하고 `admin`이면 빼기를 보인다
 * (`DELETE /sdn/centrals/{node}` — 마지막 중앙 규칙과 짝수 경고는 없다. 꺼졌거나 지운 노드는 다른 중앙이 내쫓는다).
 */
function StraysBand({ sdn, admin }: { sdn: SdnView; admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [removing, setRemoving] = useState<SdnStray | null>(null);
  const strays = sdn.strays ?? [];
  if (strays.length === 0) {
    return null;
  }
  const busy = sdn.tasks.length > 0;
  return (
    <section
      aria-labelledby="sdn-strays"
      className="flex flex-col gap-2 rounded-md border border-warning p-3 text-sm"
    >
      <h2 id="sdn-strays" className="font-medium">
        {t("sdn.strays.title")}
      </h2>
      <p className="text-muted-foreground">{t("sdn.strays.hint")}</p>
      <ul className="flex flex-col gap-2">
        {strays.map((s) => (
          <li key={s.node} className="flex flex-wrap items-center gap-2">
            <span>{t(s.gone ? "sdn.strays.gone" : "sdn.strays.held", { name: s.name })}</span>
            {admin && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                aria-label={t("sdn.strays.removeNamed", { name: s.name })}
                onClick={() => setRemoving(s)}
              >
                {t("sdn.strays.remove")}
              </Button>
            )}
          </li>
        ))}
      </ul>
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("sdn.strays.removeTitle", { name: removing?.name })}
        description={t("sdn.strays.removeDescription")}
        confirmLabel={t("sdn.strays.remove")}
        onConfirm={async () => {
          const s = removing!;
          const { data } = await callWarned(
            api.DELETE("/sdn/centrals/{node}", { params: { path: { node: s.node } } }),
          );
          trackTask(data, t("tasks.op.sdn-central-remove", { node: s.name }));
          await queryClient.invalidateQueries({ queryKey: SDN_KEY });
        }}
      />
    </section>
  );
}

/** 중앙 하나를 더한다(`sdn-central-add`). 이미 중앙인 노드, 남은 중앙 DB를 가진 노드와 막힌 노드는 고를 수 없다. */
function AddCentralDialog({ sdn, onClose }: { sdn: SdnView; onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const choices = [...(nodes.data ?? [])]
    .filter(
      (n) =>
        !n.spec.witness &&
        !sdn.centrals.some((c) => c.node === n.id) &&
        // 남은 중앙 DB가 있는 노드는 먼저 그 DB를 뺀다(리뷰 2 웹 I-3).
        !(sdn.strays ?? []).some((s) => s.node === n.id),
    )
    .sort((a, b) => a.name.localeCompare(b.name));
  const [node, setNode] = useState("");
  const chosen = node || (choices.find((n) => nodeBlocker(n, true) === null)?.id ?? "");
  const count = sdn.centrals.length + 1;

  async function submit() {
    const target = choices.find((n) => n.id === chosen);
    if (!target) {
      return false;
    }
    const { data, warning } = await callWarned(
      api.POST("/sdn/centrals", { body: { node: target.id } }),
    );
    trackTask(data, t("tasks.op.sdn-central-add", { node: target.name }));
    if (warning) {
      toast.warning(warning);
    }
    await queryClient.invalidateQueries({ queryKey: SDN_KEY });
  }

  return (
    <FormDialog
      title={t("sdn.centrals.addTitle")}
      description={t("sdn.centrals.addDescription")}
      submitLabel={t("sdn.centrals.add")}
      submitDisabled={chosen === ""}
      onClose={onClose}
      onSubmit={submit}
    >
      {choices.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("sdn.noNodes")}</p>
      ) : (
        <Field
          id="sdn-central-node"
          label={t("common.node")}
          help={t("help.sdn.centralNode")}
          info="sdn.centrals"
        >
          {(a11y) => (
            <NativeSelect
              id="sdn-central-node"
              className="w-full"
              value={chosen}
              onChange={(e) => setNode(e.target.value)}
              {...a11y}
            >
              {choices.map((n) => {
                const blocked = nodeBlocker(n, true);
                return (
                  <NativeSelectOption key={n.id} value={n.id} disabled={blocked !== null}>
                    {blocked ? `${n.name} (${t(blocked)})` : n.name}
                  </NativeSelectOption>
                );
              })}
            </NativeSelect>
          )}
        </Field>
      )}
      {count % 2 === 0 && (
        <p className="text-sm text-warning-fg">{t("sdn.warn.even", { count })}</p>
      )}
    </FormDialog>
  );
}

/**
 * 위트니스가 아닌 노드마다의 chassis 상태. `admin`이면 노드마다 설치와 "모든 노드에"(`POST /sdn/chassis`, 오프라인으로
 * 건너뛴 노드는 응답 헤더 경고)를 보인다. 새로 합류한 노드에 저절로 깔지 않는다.
 */
export function ChassisTable({ sdn, admin }: { sdn: SdnView; admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const write = admin && sdn.phase === "ready";
  const node = (id: string) => nodes.data?.find((n) => n.id === id);
  const installable = (id: string) => {
    const n = node(id);
    return n !== undefined && nodeBlocker(n, false) === null;
  };
  const failedAuto = (id: string) => {
    const r = autoRecord(sdn, id);
    return !!r && !r.task && (!!r.blocked || (r.attempts ?? 0) > 0);
  };

  async function install(body: { nodes: string[] } | { all: true }) {
    setBusy(true);
    setError(null);
    try {
      const { data, warning } = await callWarned(api.POST("/sdn/chassis", { body }));
      for (const task of data) {
        trackTask(
          task,
          t("tasks.op.sdn-chassis-install", { node: node(task.spec.node)?.name ?? task.spec.node }),
        );
      }
      if (warning) {
        toast.warning(warning);
      }
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setBusy(false);
      await queryClient.invalidateQueries({ queryKey: SDN_KEY });
    }
  }

  const { rows, pager } = useRows("sdn-chassis", sdn.chassis);

  return (
    <div className="flex flex-col gap-2">
      {write && (
        <div>
          <Button
            variant="outline"
            size="sm"
            // 될 수 없는 노드(macOS·위트니스·underlay 없음·오프라인)는 세지 않는다 — 서버 `all`도 건너뛴다(리뷰 1 #7).
            disabled={
              busy || sdn.chassis.every((c) => c.sdn?.chassis === "ready" || !installable(c.node))
            }
            onClick={() => void install({ all: true })}
          >
            {t("sdn.chassis.installAll")}
          </Button>
        </div>
      )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <Table aria-label={t("sdn.chassis.title")}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("common.node")}</TableHead>
            <TableHead>{t("common.state")}</TableHead>
            <TableHead className={PHONE_HIDDEN}>{t("sdn.chassis.encap")}</TableHead>
            <TableHead className={PHONE_HIDDEN}>{t("sdn.chassis.versions")}</TableHead>
            {write && (
              <TableHead>
                <span className="sr-only">{t("vms.actions")}</span>
              </TableHead>
            )}
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((c) => {
            const blocked = node(c.node) ? nodeBlocker(node(c.node)!, false) : null;
            return (
              <TableRow key={c.node}>
                <TableCell className={cn("font-medium", PHONE_NAME)}>{c.name}</TableCell>
                <TableCell>
                  <span className="flex flex-col gap-0.5">
                    <ChassisChip sdn={c.sdn} />
                    {c.sdn?.error && (
                      <span className="text-xs text-destructive">{c.sdn.error}</span>
                    )}
                    {blocked && <span className="text-xs text-muted-foreground">{t(blocked)}</span>}
                    {c.sdn?.chassis !== "ready" && (
                      <AutoChassisLine record={autoRecord(sdn, c.node)} />
                    )}
                  </span>
                </TableCell>
                <TableCell className={cn("font-mono text-xs", PHONE_HIDDEN)}>
                  {c.sdn?.encap_ip ?? "—"}
                </TableCell>
                <TableCell className={cn("text-xs", PHONE_HIDDEN)}>
                  {c.sdn?.ovn_version || c.sdn?.ovs_version
                    ? t("sdn.chassis.versionText", {
                        ovn: c.sdn?.ovn_version ?? "—",
                        ovs: c.sdn?.ovs_version ?? "—",
                      })
                    : "—"}
                </TableCell>
                {write && (
                  <TableCell className="text-right">
                    {c.sdn?.chassis !== "ready" &&
                      // 자동 설치가 실패했거나 멈춘 노드는 "지금 다시"(같은 요청 — 서버가 자동 기록을 지운다)
                      (failedAuto(c.node) ? (
                        <Button
                          variant="ghost"
                          size="sm"
                          disabled={busy || !installable(c.node)}
                          aria-label={t("sdnAuto.retryNamed", { name: c.name })}
                          onClick={() => void install({ nodes: [c.node] })}
                        >
                          {t("sdnAuto.retry")}
                        </Button>
                      ) : (
                        <Button
                          variant="ghost"
                          size="sm"
                          disabled={busy || !installable(c.node)}
                          aria-label={t("sdn.chassis.installNamed", { name: c.name })}
                          onClick={() => void install({ nodes: [c.node] })}
                        >
                          {t("sdn.chassis.install")}
                        </Button>
                      ))}
                  </TableCell>
                )}
              </TableRow>
            );
          })}
        </TableBody>
      </Table>
      {pager}
    </div>
  );
}
