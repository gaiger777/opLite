import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field as FormField } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { InfoButton } from "@/components/InfoButton";
import { ReasonButton, ReasonList } from "@/components/Reason";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatTime } from "@/lib/format";
import {
  agentChannel,
  fetchGuest,
  GUEST_REFRESH_MS,
  guestAddresses,
  guestKey,
  type GuestInfo,
  type GuestInfoResponse,
  guestOs,
  guestPasswordErrors,
  useGuest,
} from "@/vms/guest";
import { AgentCapabilities } from "@/vms/AgentCapabilities";
import { PendingNote } from "@/vms/VmFirmware";

/** 한 칸. `help`(한 줄)를 주면 이름 옆 ⓘ가 도움말 패널(주제 `info`)을 연다(계획 77-4). */
function Field({
  label,
  help,
  info,
  children,
}: {
  label: string;
  help?: string;
  info?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex flex-col gap-1">
      <dt className="flex items-center gap-1 text-xs text-muted-foreground">
        {label}
        {help && info && <InfoButton topic={info} label={label} line={help} />}
      </dt>
      <dd className="text-sm">{children}</dd>
    </div>
  );
}

/** 비밀번호 바꾸기가 막힌 이유: 도는 VM에서만(서버의 409 `vm_not_running`) */
function passwordReason(vm: Vm): string | null {
  return vm.status.phase === "running" ? null : "vms.guest.notRunning";
}

/** 에이전트가 답하지 않은 상태의 문구. 상태마다 다르고, 자동 설치가 아직 끝나지 않았으면 기다리라고 한다. */
function StateMessage({ vm, state }: { vm: Vm; state: GuestInfoResponse["state"] }) {
  const { t } = useTranslation();
  const tools = vm.status.guest_tools?.state;
  const key =
    state === "no_agent" && (tools === "pending" || tools === "installing") ? "installing" : state;
  return <p className="text-sm text-muted-foreground">{t(`vms.guest.state.${key}`)}</p>;
}

/** 게스트 에이전트 설정 한 줄("켜짐 (파일 시스템 얼리기, 에이전트로 끄기)") */
function settingLine(vm: Vm, t: ReturnType<typeof useTranslation>["t"]): string {
  const agent = vm.spec.guest_agent;
  if (!agent) {
    return t("vms.haOff");
  }
  return t("vms.guest.setting", {
    freeze: t(agent.freeze_fs ? "vms.guest.freezeOn" : "vms.guest.freezeOff"),
    shutdown: t(`vms.guest.shutdown.${agent.shutdown ?? "agent"}`),
  });
}

/**
 * 요약의 게스트 에이전트 카드: 설정(채널·얼리기·끄는 방법), 다음 시작 때 적용할 채널 변경, 채널이 있으면 에이전트가 알린
 * OS·호스트 이름·주소(또는 답하지 않은 까닭). 자세한 것은 "게스트" 탭에 있다.
 */
export function VmGuestCard({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const channel = agentChannel(vm);
  const guest = useGuest(vm, channel);
  const info = guest.data?.state === "answered" ? guest.data.info : undefined;
  return (
    <Card>
      <CardHeader>
        <CardTitle>
          <h2 id="vm-guest-agent">{t("vms.guest.agent")}</h2>
        </CardTitle>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        <dl aria-labelledby="vm-guest-agent" className="grid grid-cols-1 gap-4 sm:grid-cols-3">
          <Field
            label={t("vms.guest.settings")}
            help={t("help.vms.guest.settings")}
            info="vmForm.guestAgent"
          >
            {settingLine(vm, t)}
          </Field>
          {info && (
            <>
              <Field label={t("vms.guest.os")}>{guestOs(info) ?? "—"}</Field>
              <Field label={t("vms.guest.hostname")}>{info.hostname ?? "—"}</Field>
              <Field
                label={t("vms.guest.addresses")}
                help={t("help.vms.guest.addresses")}
                info="vms.guestAddresses"
              >
                {guestAddresses(info).join(", ") || "—"}
              </Field>
            </>
          )}
        </dl>
        <PendingNote vm={vm} fields={["guest_agent"]} />
        {channel && guest.data && guest.data.state !== "answered" && (
          <StateMessage vm={vm} state={guest.data.state} />
        )}
        {guest.error && (
          <p role="alert" className="text-sm text-destructive">
            {errorMessage(t, guest.error)}
          </p>
        )}
      </CardContent>
    </Card>
  );
}

/**
 * "게스트" 탭: 에이전트가 알린 OS·호스트 이름·에이전트 버전·수집 시각, NIC와 주소, 파일 시스템 사용량. "새로 고치기"는
 * 노드가 에이전트에 새로 묻게 하고 5초에 한 번만 된다. 쓰기 권한이 있으면 게스트 비밀번호를 바꿀 수 있다.
 */
export function VmGuestTab({ vm }: { vm: Vm }) {
  const { t, i18n } = useTranslation();
  const can = useVmCan(vm);
  const hint = useId();
  const queryClient = useQueryClient();
  const client = useApi();
  const guest = useGuest(vm);
  const [refreshing, setRefreshing] = useState(false);
  const [cooling, setCooling] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const [password, setPassword] = useState(false);
  // 새로 고친 뒤 5초 동안 다시 누르지 못한다.
  useEffect(() => {
    if (!cooling) {
      return;
    }
    const timer = setTimeout(() => setCooling(false), GUEST_REFRESH_MS);
    return () => clearTimeout(timer);
  }, [cooling]);
  const write = can("vm.config");
  const reason = passwordReason(vm);

  async function refresh() {
    setRefreshing(true);
    setCooling(true);
    setRefreshError(null);
    try {
      const data = await fetchGuest(vm, true, client);
      queryClient.setQueryData(guestKey(vm), data);
    } catch (err) {
      setRefreshError(errorMessage(t, err));
    } finally {
      setRefreshing(false);
    }
  }

  const data = guest.data;
  const info = data?.state === "answered" ? data.info : undefined;
  return (
    <section className="flex flex-col gap-4 pt-2">
      <h2 id="vm-guest" className="sr-only">
        {t("vms.tab.guest")}
      </h2>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={refreshing || cooling}
          onClick={() => void refresh()}
        >
          {t("vms.guest.refresh")}
        </Button>
        {write && (
          <ReasonButton
            variant="outline"
            size="sm"
            reason={reason}
            reasons={hint}
            onClick={() => setPassword(true)}
          >
            {t("vms.guest.password")}
          </ReasonButton>
        )}
        {info && (
          <span className="text-sm text-muted-foreground">
            {t("vms.guest.collected", {
              time: formatTime(new Date(info.collected_at * 1000), i18n.language),
            })}
          </span>
        )}
      </div>
      {write && <ReasonList base={hint} reasons={[reason]} />}
      {(refreshError ?? guest.error) && (
        <p role="alert" className="text-sm text-destructive">
          {refreshError ?? errorMessage(t, guest.error)}
        </p>
      )}
      <ToolsStatus vm={vm} write={write} />
      {info?.agent_kind === "orbivisor" && <AgentUpdate vm={vm} info={info} write={write} />}
      {/* 채널이 있으면 위 카드가 같은 문구를 이미 보인다 */}
      {data && data.state !== "answered" && !agentChannel(vm) && (
        <StateMessage vm={vm} state={data.state} />
      )}
      {info && <GuestDetails info={info} />}
      <AgentCapabilities
        current={
          info ? (info.agent_kind ?? "qemu_ga") : data?.state === "no_agent" ? "none" : undefined
        }
      />
      {password && <GuestPasswordDialog vm={vm} info={info} onClose={() => setPassword(false)} />}
    </section>
  );
}

/**
 * 자동 설치 상태(계획 96): 설치 중·끝남(에이전트 종류·판)·실패(까닭). 쓰기 권한이 있으면 "다시 깔기"(다음 시작 때 도구 CD).
 */
function ToolsStatus({ vm, write }: { vm: Vm; write: boolean }) {
  const { t } = useTranslation();
  const client = useApi();
  const queryClient = useQueryClient();
  const [busy, setBusy] = useState(false);
  const tools = vm.status.guest_tools;
  if (!tools) {
    return null;
  }
  async function reinstall() {
    setBusy(true);
    try {
      await call(
        client.POST("/vms/{key}/guest/tools/reinstall", { params: { path: { key: vm.id } } }),
      );
      toast.success(t("vms.guest.tools.reinstalled"));
      await queryClient.invalidateQueries();
    } catch (err) {
      toast.error(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }
  const detail =
    tools.state === "done"
      ? [tools.agent && t(`vms.guest.kind.${tools.agent}`), tools.version].filter(Boolean).join(" ")
      : (tools.error ?? "");
  return (
    <div
      role="status"
      className="flex flex-wrap items-center gap-2 rounded-md border px-3 py-2 text-sm"
    >
      <span className="font-medium">{t("vms.guest.tools.title")}</span>
      <span>{t(`vms.guest.tools.state.${tools.state}`)}</span>
      {detail && <span className="text-muted-foreground">{detail}</span>}
      {write && tools.state !== "pending" && vm.spec.guest_agent?.install && (
        <Button
          variant="outline"
          size="sm"
          className="ml-auto"
          disabled={busy}
          onClick={() => void reinstall()}
        >
          {t("vms.guest.tools.reinstall")}
        </Button>
      )}
    </div>
  );
}

/**
 * 에이전트 업데이트(계획 140): 켜진 VM의 Orbivisor 에이전트 판과, VM이 도는 노드의 도구 ISO 판이 다르면 "새 판 있음". 쓰기
 * 권한이 있으면 다시 켜지 않고 그 판으로 바꾼다(에이전트가 서명을 확인한다 — 안 되면 서버가 까닭을 알린다).
 */
function AgentUpdate({ vm, info, write }: { vm: Vm; info: GuestInfo; write: boolean }) {
  const { t } = useTranslation();
  const client = useApi();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const [confirm, setConfirm] = useState(false);
  const latest = nodes.data?.find((n) => n.id === vm.status.node)?.status.guest_tools?.version;
  const current = info.agent_version ?? undefined;
  const newer = latest !== undefined && current !== undefined && latest !== current;
  return (
    <div className="flex flex-wrap items-center gap-2 rounded-md border px-3 py-2 text-sm">
      <span className="font-medium">{t("vms.guest.update.title")}</span>
      <span>{current ?? "—"}</span>
      {newer && (
        <Badge variant="secondary">{t("vms.guest.update.newer", { version: latest })}</Badge>
      )}
      {write && (
        <Button variant="outline" size="sm" className="ml-auto" onClick={() => setConfirm(true)}>
          {t("vms.guest.update.button")}
        </Button>
      )}
      <ConfirmDialog
        open={confirm}
        onOpenChange={setConfirm}
        title={t("vms.guest.update.confirmTitle", { name: vm.name })}
        description={t("vms.guest.update.confirmDescription", {
          from: current ?? "—",
          to: latest ?? "—",
        })}
        confirmLabel={t("vms.guest.update.button")}
        onConfirm={async () => {
          await call(
            client.POST("/vms/{key}/guest/tools/update", { params: { path: { key: vm.id } } }),
          );
          toast.success(t("vms.guest.update.started"));
          await queryClient.invalidateQueries();
        }}
      />
    </div>
  );
}

function GuestDetails({ info }: { info: GuestInfo }) {
  const { t } = useTranslation();
  const nics = info.interfaces ?? [];
  const filesystems = info.filesystems ?? [];
  const m = info.metrics;
  return (
    <>
      <dl className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <Field label={t("vms.guest.os")}>{guestOs(info) ?? "—"}</Field>
        <Field label={t("vms.guest.kernel")}>{info.os?.kernel ?? "—"}</Field>
        <Field label={t("vms.guest.hostname")}>{info.hostname ?? "—"}</Field>
        <Field label={t("vms.guest.agentVersion")}>
          {[info.agent_kind && t(`vms.guest.kind.${info.agent_kind}`), info.agent_version]
            .filter(Boolean)
            .join(" ") || "—"}
        </Field>
      </dl>
      {m && (
        <section className="flex flex-col gap-2">
          <h3 id="vm-guest-metrics" className="font-medium">
            {t("vms.guest.metrics.title")}
          </h3>
          <dl
            aria-labelledby="vm-guest-metrics"
            className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4"
          >
            <Field label={t("vms.guest.metrics.cpu")}>
              {m.cpu_percent != null ? `${m.cpu_percent} % · ${m.cpus} CPU` : `${m.cpus} CPU`}
            </Field>
            <Field label={t("vms.guest.metrics.memory")}>
              {t("vms.guest.metrics.memoryValue", {
                available: formatBytes(m.mem_available),
                total: formatBytes(m.mem_total),
              })}
            </Field>
            <Field label={t("vms.guest.metrics.cache")}>{formatBytes(m.mem_cached)}</Field>
            <Field label={t("vms.guest.metrics.load")}>
              {(m.load_x100 ?? [0, 0, 0]).map((x) => (x / 100).toFixed(2)).join(" ")}
            </Field>
          </dl>
          {(m.top ?? []).length > 0 && (
            <Table aria-labelledby="vm-guest-metrics">
              <TableHeader>
                <TableRow>
                  <TableHead>{t("vms.guest.metrics.process")}</TableHead>
                  <TableHead>PID</TableHead>
                  <TableHead>CPU</TableHead>
                  <TableHead>{t("vms.guest.metrics.rss")}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {(m.top ?? []).map((p) => (
                  <TableRow key={p.pid}>
                    <TableCell>{p.name}</TableCell>
                    <TableCell className="tabular-nums">{p.pid}</TableCell>
                    <TableCell className="tabular-nums">{p.cpu_percent} %</TableCell>
                    <TableCell className="tabular-nums">{formatBytes(p.rss)}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </section>
      )}
      <section className="flex flex-col gap-2">
        <h3 id="vm-guest-nics" className="font-medium">
          {t("vms.nics")}
        </h3>
        <Table aria-labelledby="vm-guest-nics">
          <TableHeader>
            <TableRow>
              <TableHead>{t("common.name")}</TableHead>
              <TableHead>{t("vms.mac")}</TableHead>
              <TableHead>{t("vms.guest.addresses")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {nics.length === 0 && (
              <TableRow>
                <TableCell colSpan={3} className="text-center text-muted-foreground">
                  {t("vms.noNics")}
                </TableCell>
              </TableRow>
            )}
            {nics.map((nic) => (
              <TableRow key={nic.name}>
                <TableCell>{nic.name}</TableCell>
                <TableCell className="font-mono text-xs">{nic.mac ?? "—"}</TableCell>
                <TableCell className="font-mono text-xs">
                  {(nic.addresses ?? []).map((a) => `${a.ip}/${a.prefix}`).join(", ") || "—"}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </section>
      <section className="flex flex-col gap-2">
        <h3 id="vm-guest-fs" className="font-medium">
          {t("vms.guest.filesystems")}
        </h3>
        <Table aria-labelledby="vm-guest-fs">
          <TableHeader>
            <TableRow>
              <TableHead>{t("vms.guest.mountpoint")}</TableHead>
              <TableHead>{t("vms.guest.fstype")}</TableHead>
              <TableHead>{t("vms.guest.usage")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {filesystems.length === 0 && (
              <TableRow>
                <TableCell colSpan={3} className="text-center text-muted-foreground">
                  {t("vms.guest.noFilesystems")}
                </TableCell>
              </TableRow>
            )}
            {filesystems.map((fs) => (
              <TableRow key={fs.mountpoint}>
                <TableCell className="font-mono text-xs">{fs.mountpoint}</TableCell>
                <TableCell>{fs.fstype}</TableCell>
                <TableCell>
                  {fs.used_bytes != null && fs.total_bytes != null && fs.total_bytes > 0
                    ? t("vms.guest.used", {
                        used: formatBytes(fs.used_bytes),
                        total: formatBytes(fs.total_bytes),
                        percent: Math.round((fs.used_bytes * 100) / fs.total_bytes),
                      })
                    : "—"}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </section>
    </>
  );
}

/**
 * 게스트 비밀번호 설정(`POST /vms/{key}/guest/password`). 열 때만 그리므로 닫으면 입력이 사라지고, 비밀번호는 알림·오류에
 * 넣지 않는다. 사용자 이름은 Windows 게스트면 Administrator, 아니면 root로 채워 둔다.
 */
export function GuestPasswordDialog({
  vm,
  info,
  onClose,
}: {
  vm: Vm;
  info: GuestInfo | undefined;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const [user, setUser] = useState(info?.os?.id === "mswindows" ? "Administrator" : "root");
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [errors, setErrors] = useState<Record<string, string>>({});

  async function submit() {
    const found = guestPasswordErrors(user, password, again);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const done = await call(
      api.POST("/vms/{key}/guest/password", {
        params: { path: { key: vm.id } },
        body: { user, password },
      }),
    );
    toast.success(t("vms.guest.passwordSet", { user: done.user, name: vm.name }));
  }

  return (
    <FormDialog
      title={t("vms.guest.passwordTitle", { name: vm.name })}
      description={t("vms.guest.passwordDescription")}
      submitLabel={t("common.save")}
      onClose={onClose}
      onSubmit={submit}
    >
      <FormField
        id="guest-user"
        label={t("vms.guest.user")}
        error={errors.user}
        help={t("help.vms.guest.user")}
      >
        {(a11y) => (
          <Input
            id="guest-user"
            {...a11y}
            autoComplete="off"
            value={user}
            onChange={(e) => setUser(e.target.value)}
          />
        )}
      </FormField>
      <FormField
        id="guest-password"
        label={t("vms.guest.newPassword")}
        error={errors.password}
        help={t("help.vms.guest.newPassword")}
      >
        {(a11y) => (
          <Input
            id="guest-password"
            {...a11y}
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
        )}
      </FormField>
      <FormField
        id="guest-password-again"
        label={t("vms.guest.passwordAgain")}
        error={errors.again}
        help={t("help.vms.guest.passwordAgain")}
      >
        {(a11y) => (
          <Input
            id="guest-password-again"
            {...a11y}
            type="password"
            autoComplete="new-password"
            value={again}
            onChange={(e) => setAgain(e.target.value)}
          />
        )}
      </FormField>
    </FormDialog>
  );
}
