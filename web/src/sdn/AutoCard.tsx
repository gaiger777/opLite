// SDN 자동 관리(계획 92-4 — 설계 §11): 상태 화면의 "자동 관리" 구획(뜻·대기 까닭·마지막 일·노드마다 기록, 바꾸기·끄기), 손으로
// 세운 SDN의 "자동 관리 켜기" 카드(미리 보기 뒤 켬), 준비 전 위 띠(자동으로 세우는 중 — 단계·마지막 오류, "SDN 끄기")와 chassis
// 표 줄의 자동 기록. 문구는 `sdnAuto.*`(SDN 화면 경로가 함께 받는다). 요청은 지금 범위의 API(`useApi`)로 보낸다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Node } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { InfoButton } from "@/components/InfoButton";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { formatStamp } from "@/lib/format";
import {
  AUTO_CENTRALS,
  type AutoNodeState,
  type AutoPreview,
  callWarned,
  nodeName,
  SDN_KEY,
  type SdnAutoView,
  type SdnView,
} from "@/sdn/sdn";
import { trackTask } from "@/tasks/tasks";

/** 바꾸기 대화상자의 "꺼진 중앙을 바꾸기까지"(초): 5분~24시간 */
const REPLACE_AFTER = [300, 600, 1800, 3600, 7200, 21600, 86400] as const;

/** 초 → "30분"·"1시간"(번역) */
function duration(t: (key: string, values?: Record<string, unknown>) => string, secs: number) {
  return secs % 3600 === 0
    ? t("sdnAuto.hours", { count: secs / 3600 })
    : t("sdnAuto.minutes", { count: Math.round(secs / 60) });
}

/** 기록 한 줄의 글: 도는 중·멈춤(까닭)·실패(시도·다음 시각) */
export function recordText(
  t: (key: string, values?: Record<string, unknown>) => string,
  r: AutoNodeState,
): string | null {
  if (r.task) {
    return t("sdnAuto.record.running");
  }
  if (r.blocked) {
    return t("sdnAuto.record.stopped", { error: r.last_error ?? "" });
  }
  if ((r.attempts ?? 0) > 0) {
    return t("sdnAuto.record.failed", {
      count: r.attempts,
      time: r.next_at ? formatStamp(new Date(r.next_at * 1000)) : "—",
      error: r.last_error ?? "",
    });
  }
  return null;
}

/** chassis 표 줄 아래의 자동 기록(없으면 아무것도) */
export function AutoChassisLine({ record }: { record: AutoNodeState | undefined }) {
  const { t } = useTranslation();
  // 첫 세우기·중앙 기록은 "자동 관리" 구획에
  const text = record?.role === "chassis" ? recordText(t, record) : null;
  if (!record || !text) {
    return null;
  }
  return (
    <span
      data-auto-record
      className={record.blocked || record.attempts ? "text-xs text-warning-fg" : "text-xs"}
    >
      {text}
    </span>
  );
}

/** "지금 다시": 그 노드의 자동 일을 손 요청으로 곧바로(서버가 기록을 지운다) */
function useRetry() {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  return async (node: string, role: AutoNodeState["role"]) => {
    const name = nodeName(nodes.data, node);
    try {
      if (role === "init") {
        const task = await call(api.POST("/sdn", { body: { node } }));
        trackTask(task, t("tasks.op.sdn-init", { node: name }));
      } else if (role === "central") {
        const { data } = await callWarned(api.POST("/sdn/centrals", { body: { node } }));
        trackTask(data, t("tasks.op.sdn-central-add", { node: name }));
      } else {
        const { data } = await callWarned(api.POST("/sdn/chassis", { body: { nodes: [node] } }));
        for (const task of data) {
          trackTask(task, t("tasks.op.sdn-chassis-install", { node: name }));
        }
      }
    } catch (err) {
      toast.error(errorMessage(t, err));
    } finally {
      await queryClient.invalidateQueries({ queryKey: SDN_KEY });
    }
  };
}

/**
 * 준비 전 위 띠(자동으로 세울 때): 첫 세우기 Task의 단계, 기다리는 까닭·마지막 오류, admin이면 "SDN 끄기"(`DELETE /sdn` — 중앙이
 * 없고 도는 SDN Task가 없을 때만 서버가 받는다).
 */
export function AutoBand({ sdn, admin }: { sdn: SdnView; admin: boolean }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const tasks = useList("task");
  const [asking, setAsking] = useState(false);
  if (!sdn.auto || sdn.phase === "ready") {
    return null;
  }
  const init = tasks.data?.find((x) => sdn.tasks.includes(x.id) && x.spec.op.kind === "sdn-init");
  const stage = init?.status.progress?.stage;
  const busy = sdn.tasks.length > 0;
  const off = admin && sdn.centrals.length === 0;
  return (
    <section
      aria-labelledby="sdn-auto-band"
      data-sdn-auto-band
      className="flex flex-col gap-2 rounded-md border border-info/40 bg-info/5 p-3 text-sm"
    >
      <h2 id="sdn-auto-band" className="font-medium">
        {t("sdnAuto.band.title")}
      </h2>
      <p role="status" aria-live="polite">
        {stage
          ? t("sdnAuto.band.stage", {
              stage: t(`tasks.sdnStage.${stage}`, { defaultValue: stage }),
            })
          : busy
            ? t("sdnAuto.band.running")
            : (sdn.auto.waiting ?? t("sdnAuto.band.waiting"))}
      </p>
      {off && (
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" size="sm" disabled={busy} onClick={() => setAsking(true)}>
            {t("sdnAuto.band.disable")}
          </Button>
          {busy && (
            <span className="text-xs text-muted-foreground">{t("sdnAuto.band.disableBusy")}</span>
          )}
        </div>
      )}
      <ConfirmDialog
        open={asking}
        onOpenChange={setAsking}
        title={t("sdnAuto.band.disableTitle")}
        description={t("sdnAuto.band.disableDescription")}
        confirmLabel={t("sdnAuto.band.disableConfirm")}
        onConfirm={async () => {
          await call(api.DELETE("/sdn"));
          toast.success(t("sdnAuto.band.disabled"));
          await queryClient.invalidateQueries({ queryKey: SDN_KEY });
        }}
      />
    </section>
  );
}

/**
 * "자동 관리" 구획: 켜져 있으면 뜻(목표·바꾸기 시간·빠진 노드)·대기 까닭·마지막 일·중앙 일 기록과 admin의 바꾸기·끄기, 손으로
 * 세운 준비된 SDN이면 "자동 관리 켜기" 카드. `builtin`(모든 노드가 `sdn-builtin`)이 아니면 아무것도 그리지 않는다.
 */
export function AutoSection({
  sdn,
  admin,
  builtin,
}: {
  sdn: SdnView;
  admin: boolean;
  builtin: boolean;
}) {
  if (!builtin) {
    return null;
  }
  if (!sdn.auto) {
    return sdn.phase === "ready" && admin ? <AutoOffer /> : null;
  }
  return <AutoOn auto={sdn.auto} admin={admin} ready={sdn.phase === "ready"} />;
}

function Fact({
  label,
  wide = false,
  children,
}: {
  label: string;
  /** 긴 글(서버 문장) — 한 줄을 다 쓴다 */
  wide?: boolean;
  children: React.ReactNode;
}) {
  return (
    <div
      className={
        wide
          ? "flex min-w-0 flex-col gap-0.5 sm:col-span-2 lg:col-span-4"
          : "flex min-w-0 flex-col gap-0.5"
      }
    >
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="min-w-0 text-sm break-words">{children}</dd>
    </div>
  );
}

function AutoOn({ auto, admin, ready }: { auto: SdnAutoView; admin: boolean; ready: boolean }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const retry = useRetry();
  const [editing, setEditing] = useState(false);
  const [turningOff, setTurningOff] = useState(false);
  const names = (ids: readonly string[] | undefined) =>
    (ids ?? []).map((id) => nodeName(nodes.data, id)).join(", ") || t("sdnAuto.section.none");
  // chassis 기록은 chassis 표의 줄에, 첫 세우기·중앙 더하기 기록은 여기에
  const work = auto.nodes.filter((n) => n.state.role !== "chassis" && recordText(t, n.state));
  return (
    <Section
      title={t("sdnAuto.section.title")}
      description={t(
        auto.created_with_cluster ? "sdnAuto.section.hintCreated" : "sdnAuto.section.hint",
      )}
      actions={
        <>
          <InfoButton
            topic="sdn.auto"
            label={t("sdnAuto.section.title")}
            line={t("sdnAuto.section.hint")}
          />
          {admin && (
            <>
              <Button variant="outline" size="sm" onClick={() => setEditing(true)}>
                {t("sdnAuto.section.change")}
              </Button>
              <Button variant="outline" size="sm" onClick={() => setTurningOff(true)}>
                {t("sdnAuto.section.turnOff")}
              </Button>
            </>
          )}
        </>
      }
    >
      <Card className="gap-3 px-4 py-3">
        <div className="flex items-center gap-2">
          <StatusChip tone="success">{t("sdnAuto.section.on")}</StatusChip>
        </div>
        <dl className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
          <Fact label={t("sdnAuto.section.target")}>
            {t("sdnAuto.target.count", { count: auto.spec.centrals })}
          </Fact>
          <Fact label={t("sdnAuto.section.replaceAfter")}>
            {duration(t, auto.spec.replace_after_secs)}
          </Fact>
          <Fact label={t("sdnAuto.section.noChassis")}>{names(auto.spec.no_chassis)}</Fact>
          <Fact label={t("sdnAuto.section.noCentral")}>{names(auto.spec.no_central)}</Fact>
          {/* 준비 전에는 위 띠가 기다리는 까닭을 보인다 */}
          {auto.waiting && ready && (
            <Fact wide label={t("sdnAuto.section.waiting")}>
              <span data-auto-waiting>{auto.waiting}</span>
            </Fact>
          )}
          {auto.last_action && (
            <Fact wide label={t("sdnAuto.section.lastAction")}>
              {auto.last_action}
            </Fact>
          )}
        </dl>
        {work.length > 0 && (
          <ul aria-label={t("sdnAuto.section.work")} className="flex flex-col gap-2 text-sm">
            {work.map((n) => (
              <li key={n.node} className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{n.name}</span>
                <span className="text-muted-foreground">{t(`sdnAuto.role.${n.state.role}`)}</span>
                <span className={n.state.task ? undefined : "text-warning-fg"}>
                  {recordText(t, n.state)}
                </span>
                {admin && !n.state.task && (
                  <Button
                    variant="outline"
                    size="sm"
                    aria-label={t("sdnAuto.retryNamed", { name: n.name })}
                    onClick={() => void retry(n.node, n.state.role)}
                  >
                    {t("sdnAuto.retry")}
                  </Button>
                )}
              </li>
            ))}
          </ul>
        )}
      </Card>
      {editing && <AutoSettingsDialog auto={auto} onClose={() => setEditing(false)} />}
      <ConfirmDialog
        open={turningOff}
        onOpenChange={setTurningOff}
        title={t("sdnAuto.section.turnOffTitle")}
        description={t("sdnAuto.section.turnOffDescription")}
        confirmLabel={t("sdnAuto.section.turnOffConfirm")}
        onConfirm={async () => {
          await call(api.DELETE("/sdn/auto"));
          await queryClient.invalidateQueries({ queryKey: SDN_KEY });
        }}
      />
    </Section>
  );
}

/** 노드 체크 목록(빠질 노드) — 위트니스·macOS 노드는 SDN이 없으니 뺀다 */
function NodeChecks({
  id,
  legend,
  nodes,
  value,
  onChange,
}: {
  id: string;
  legend: string;
  nodes: readonly Node[];
  value: readonly string[];
  onChange(next: string[]): void;
}) {
  return (
    <fieldset className="flex min-w-0 flex-col gap-1.5">
      <legend className="mb-1 text-sm font-medium">{legend}</legend>
      <div className="flex flex-wrap gap-x-4 gap-y-1.5">
        {nodes.map((n) => (
          <label key={n.id} htmlFor={`${id}-${n.id}`} className="flex items-center gap-1.5 text-sm">
            <input
              id={`${id}-${n.id}`}
              type="checkbox"
              checked={value.includes(n.id)}
              onChange={(e) =>
                onChange(e.target.checked ? [...value, n.id] : value.filter((x) => x !== n.id))
              }
            />
            {n.name}
          </label>
        ))}
      </div>
    </fieldset>
  );
}

/** 자동 관리 바꾸기(`PUT /sdn/auto` — 통째로): 중앙 목표·바꾸기 시간·빠질 노드 둘 */
function AutoSettingsDialog({ auto, onClose }: { auto: SdnAutoView; onClose(): void }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const [centrals, setCentrals] = useState(auto.spec.centrals);
  const [after, setAfter] = useState(auto.spec.replace_after_secs);
  const [noChassis, setNoChassis] = useState<string[]>(auto.spec.no_chassis ?? []);
  const [noCentral, setNoCentral] = useState<string[]>(auto.spec.no_central ?? []);
  const list = [...(nodes.data ?? [])]
    .filter((n) => !n.spec.witness && n.status.hypervisor !== "qemu-hvf")
    .sort((a, b) => a.name.localeCompare(b.name));
  const choices = REPLACE_AFTER.includes(after as never)
    ? REPLACE_AFTER
    : [...REPLACE_AFTER, after].sort((a, b) => a - b);
  return (
    <FormDialog
      title={t("sdnAuto.settings.title")}
      description={t("sdnAuto.settings.description")}
      submitLabel={t("common.save")}
      onClose={onClose}
      onSubmit={async () => {
        await call(
          api.PUT("/sdn/auto", {
            body: {
              centrals,
              replace_after_secs: after,
              no_chassis: noChassis,
              no_central: noCentral,
            },
          }),
        );
        await queryClient.invalidateQueries({ queryKey: SDN_KEY });
      }}
    >
      <Field id="sdn-auto-centrals" label={t("sdnAuto.section.target")}>
        {(a11y) => (
          <NativeSelect
            id="sdn-auto-centrals"
            className="w-full"
            value={String(centrals)}
            onChange={(e) => setCentrals(Number(e.target.value))}
            {...a11y}
          >
            {AUTO_CENTRALS.map((n) => (
              <NativeSelectOption key={n} value={String(n)}>
                {t("sdnAuto.target.count", { count: n })}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id="sdn-auto-after"
        label={t("sdnAuto.section.replaceAfter")}
        help={t("sdnAuto.settings.replaceHint")}
      >
        {(a11y) => (
          <NativeSelect
            id="sdn-auto-after"
            className="w-full"
            value={String(after)}
            onChange={(e) => setAfter(Number(e.target.value))}
            {...a11y}
          >
            {choices.map((s) => (
              <NativeSelectOption key={s} value={String(s)}>
                {duration(t, s)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <NodeChecks
        id="sdn-auto-no-chassis"
        legend={t("sdnAuto.section.noChassis")}
        nodes={list}
        value={noChassis}
        onChange={setNoChassis}
      />
      <NodeChecks
        id="sdn-auto-no-central"
        legend={t("sdnAuto.section.noCentral")}
        nodes={list}
        value={noCentral}
        onChange={setNoCentral}
      />
    </FormDialog>
  );
}

/** 손으로 세운 SDN: "자동 관리 켜기" 카드와 미리 보기 대화상자 */
function AutoOffer() {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <Section title={t("sdnAuto.section.title")}>
      <Card className="flex-row flex-wrap items-center gap-3 px-4 py-3">
        <StatusChip tone="neutral">{t("sdnAuto.section.off")}</StatusChip>
        <p className="min-w-0 flex-1 text-sm text-muted-foreground">{t("sdnAuto.offer.text")}</p>
        <Button variant="outline" size="sm" onClick={() => setOpen(true)}>
          {t("sdnAuto.offer.open")}
        </Button>
      </Card>
      {open && <EnableAutoDialog onClose={() => setOpen(false)} />}
    </Section>
  );
}

/** 미리 보기(`PUT /sdn/auto?dry_run=true`, 기본값)를 보이고 켠다(`PUT /sdn/auto {}`). */
function EnableAutoDialog({ onClose }: { onClose(): void }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const preview = useQuery({
    // `SDN_KEY` 밑이 아니다 — 켠 뒤 상태를 다시 읽을 때 미리 보기를 또 묻지 않게
    queryKey: ["sdn-auto-preview"],
    queryFn: () => call(api.PUT("/sdn/auto", { params: { query: { dry_run: true } }, body: {} })),
    gcTime: 0,
  });
  // 켜기는 되돌릴 수 있는 일이라 확인(빨간 단추) 대화상자가 아니라 보통 대화상자다.
  return (
    <FormDialog
      title={t("sdnAuto.offer.title")}
      description={t("sdnAuto.offer.description")}
      submitLabel={t("sdnAuto.offer.confirm")}
      submitDisabled={!preview.isSuccess}
      onClose={onClose}
      onSubmit={async () => {
        await call(api.PUT("/sdn/auto", { body: {} }));
        await queryClient.invalidateQueries({ queryKey: SDN_KEY });
      }}
    >
      <PreviewList preview={preview.data} error={preview.error} nodes={nodes.data} />
    </FormDialog>
  );
}

/** 미리 보기 목록(읽는 중·실패 포함) */
export function PreviewList({
  preview,
  error,
  nodes,
}: {
  preview: AutoPreview | undefined;
  error: unknown;
  nodes: readonly Node[] | undefined;
}) {
  const { t } = useTranslation();
  if (error) {
    return (
      <p role="alert" className="text-sm text-destructive">
        {errorMessage(t, error)}
      </p>
    );
  }
  if (!preview) {
    return <p className="text-sm text-muted-foreground">{t("sdnAuto.preview.status.checking")}</p>;
  }
  const names = (ids: readonly string[]) => ids.map((id) => nodeName(nodes, id)).join(", ");
  const lines = [
    preview.init_node && t("sdnAuto.preview.init", { node: nodeName(nodes, preview.init_node) }),
    preview.chassis_to_install.length > 0 &&
      t("sdnAuto.preview.chassis", { names: names(preview.chassis_to_install) }),
    preview.centrals_to_add.length > 0 &&
      t("sdnAuto.preview.centrals", { names: names(preview.centrals_to_add) }),
    ...preview.skipped.map((s) =>
      t("sdnAuto.preview.skipped", { node: nodeName(nodes, s.node), reason: s.reason }),
    ),
  ].filter((x): x is string => !!x);
  return (
    <ul aria-label={t("sdnAuto.preview.title")} className="flex flex-col gap-1 text-sm">
      {(lines.length > 0 ? lines : [t("sdnAuto.preview.nothing")]).map((line) => (
        <li key={line}>{line}</li>
      ))}
    </ul>
  );
}
