import { useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Check, Circle, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { nowSecs, useZoned } from "@/backups/BackupGuard";
import { checkHint } from "@/backups/recovery/checkHint";
import {
  CHECK_TONE,
  type CheckAttempt,
  elapsedSecs,
  isActive,
  isFinished,
  promoteSources,
  type RecoveryCheck,
  refreshChecks,
  STEPS,
  stepOf,
} from "@/backups/recovery/points";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { formatDuration } from "@/dr/model";

/** 이름과 값 한 줄(`dl` 안) */
function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[8rem_1fr] gap-2 text-sm">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </div>
  );
}

type Confirm = "cancel" | "cleanup" | "remove" | "promote";

/**
 * 복구 시험 서랍(계획 108 §7): 요약, 시도마다 단계 막대·시험 VM(링크)·게스트 OS·주소·까닭, 동작(상태마다 — 도는 동안 "시험
 * 취소", `kept`면 "뒷정리"·"운영으로 넘기기"(네트워크 맵, 확인 문구 = 시험 이름)와 시험 VM 콘솔 링크, 끝났으면 "지우기").
 */
export function RecoveryCheckSheet({ check, onClose }: { check: RecoveryCheck; onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const time = useZoned();
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const s = check.status;
  const attempts = s.attempts ?? [];
  // 남긴 시험 VM(통과한 시도)
  const kept = s.state === "kept" ? attempts.find((a) => a.phase === "passed" && a.vm) : undefined;
  const canChange = perms.has("backup.restore");
  const busy = s.cancel_requested || s.cleanup_requested || s.promote !== undefined;
  const took = elapsedSecs(check, nowSecs());
  const key = { params: { path: { key: check.id } } };

  async function act(kind: "cancel" | "cleanup") {
    await call(
      kind === "cancel"
        ? api.POST("/recovery-checks/{key}/actions/cancel", key)
        : api.POST("/recovery-checks/{key}/actions/cleanup", key),
    );
    await refreshChecks(queryClient);
  }

  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="lg" className="overflow-y-auto">
        <SheetTitle className="px-4 pt-4 text-lg">
          {t("recoveryChecks.sheet.title", { name: check.name })}
        </SheetTitle>
        <SheetDescription className="px-4 text-sm text-muted-foreground">
          {t("recoveryChecks.sheet.description")}
        </SheetDescription>
        <div className="flex flex-col gap-6 px-4 pb-4">
          <dl className="flex flex-col gap-2">
            <Row label={t("common.state")}>
              <StatusChip
                tone={CHECK_TONE[s.state]}
                busy={isActive(s.state)}
                hint={checkHint(s.state)}
              >
                {t(`recoveryChecks.state.${s.state}`)}
              </StatusChip>
            </Row>
            <Row label={t("recoveryChecks.sheet.pool")}>{check.spec.pool}</Row>
            {check.spec.node && <Row label={t("recoveryChecks.check.node")}>{check.spec.node}</Row>}
            {check.spec.wait && (
              <Row label={t("recoveryChecks.sheet.wait")}>
                {t(`recoveryChecks.check.waitKind.${check.spec.wait}`)}
              </Row>
            )}
            <Row label={t("recoveryChecks.sheet.keep")}>
              {t(check.spec.keep ? "common.yes" : "common.no")}
            </Row>
            <Row label={t("recoveryChecks.list.started")}>
              {s.started_at !== undefined ? time(s.started_at) : "—"}
            </Row>
            <Row label={t("recoveryChecks.list.took")}>
              {took !== undefined ? formatDuration(took) : "—"}
            </Row>
          </dl>
          {s.error && (
            <p role="alert" className="text-sm text-destructive">
              {s.error}
            </p>
          )}
          {kept && (
            <div className="flex flex-col items-start gap-2 rounded-md border px-3 py-2 text-sm">
              <p>{t("recoveryChecks.sheet.keptHint", { vm: kept.vm })}</p>
              <Button variant="outline" size="sm" asChild>
                <Link to={`/vms/${encodeURIComponent(kept.vm!)}/console`}>
                  {t("recoveryChecks.sheet.console")}
                </Link>
              </Button>
            </div>
          )}
          {s.promote && (
            <p className="text-sm text-muted-foreground">{t("recoveryChecks.sheet.promoting")}</p>
          )}
          {s.cancel_requested && !isFinished(s.state) && (
            <p className="text-sm text-muted-foreground">
              {t("recoveryChecks.sheet.cancelRequested")}
            </p>
          )}
          {s.cleanup_requested && !isFinished(s.state) && (
            <p className="text-sm text-muted-foreground">
              {t("recoveryChecks.sheet.cleanupRequested")}
            </p>
          )}
          {canChange && (
            <div className="flex flex-wrap gap-2">
              {isActive(s.state) && !s.cancel_requested && (
                <Button variant="outline" size="sm" onClick={() => setConfirm("cancel")}>
                  {t("recoveryChecks.action.cancel")}
                </Button>
              )}
              {s.state === "kept" && !busy && (
                <>
                  <Button variant="outline" size="sm" onClick={() => setConfirm("promote")}>
                    {t("recoveryChecks.action.promote")}
                  </Button>
                  <Button variant="outline" size="sm" onClick={() => setConfirm("cleanup")}>
                    {t("recoveryChecks.action.cleanup")}
                  </Button>
                </>
              )}
              {isFinished(s.state) && (
                <Button variant="outline" size="sm" onClick={() => setConfirm("remove")}>
                  {t("common.delete")}
                </Button>
              )}
            </div>
          )}
          <section className="flex flex-col gap-3" aria-labelledby="check-attempts">
            <h3 id="check-attempts" className="font-medium">
              {t("recoveryChecks.sheet.attempts")}
            </h3>
            {attempts.length === 0 ? (
              <p className="text-sm text-muted-foreground">
                {t("recoveryChecks.sheet.noAttempts")}
              </p>
            ) : (
              attempts.map((a, i) => <Attempt key={`${a.backup}-${i}`} attempt={a} n={i + 1} />)
            )}
          </section>
        </div>
        {(confirm === "cancel" || confirm === "cleanup") && (
          <ConfirmDialog
            open
            onOpenChange={(open) => !open && setConfirm(null)}
            title={t(`recoveryChecks.${confirm}.title`, { name: check.name })}
            description={t(`recoveryChecks.${confirm}.description`)}
            confirmLabel={t(`recoveryChecks.action.${confirm}`)}
            onConfirm={() => act(confirm)}
          />
        )}
        {confirm === "remove" && (
          <ConfirmDialog
            open
            onOpenChange={(open) => !open && setConfirm(null)}
            title={t("recoveryChecks.remove.title", { name: check.name })}
            description={t("recoveryChecks.remove.description")}
            confirmLabel={t("common.delete")}
            onConfirm={async () => {
              await call(api.DELETE("/recovery-checks/{key}", key));
              onClose();
              await refreshChecks(queryClient);
            }}
          />
        )}
        {confirm === "promote" && kept && (
          <PromoteDialog check={check} vm={kept.vm!} onClose={() => setConfirm(null)} />
        )}
      </SheetContent>
    </Sheet>
  );
}

/** 시도 하나: 단계 막대·VM·게스트·까닭 */
function Attempt({ attempt: a, n }: { attempt: CheckAttempt; n: number }) {
  const { t } = useTranslation();
  const at = stepOf(a.phase);
  const failed = a.phase === "failed" || a.result === "failed";
  const ended = a.phase === "cleaned";
  const ips = a.guest?.ips ?? [];
  return (
    <div className="flex flex-col gap-2 rounded-md border px-3 py-2">
      <p className="text-sm font-medium">
        {t("recoveryChecks.sheet.attempt", { n, backup: a.backup_name })}
      </p>
      <ol
        aria-label={t("recoveryChecks.sheet.stepsOf", {
          n,
          phase: t(`recoveryChecks.phase.${a.phase}`),
        })}
        className="flex flex-wrap gap-1"
      >
        {STEPS.map((step, i) => {
          const done = i < at || (ended && i === at);
          const current = i === at && !ended;
          const bad = step === "result" && failed && i <= at;
          const Icon = bad ? X : done ? Check : Circle;
          return (
            <li
              key={step}
              aria-current={current ? "step" : undefined}
              className={cn(
                "inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-xs",
                bad
                  ? "bg-danger-soft text-danger-fg"
                  : done
                    ? "bg-success-soft text-success-fg"
                    : current
                      ? "bg-info-soft text-info-fg"
                      : "bg-muted text-muted-foreground",
              )}
            >
              <Icon aria-hidden className="size-3" />
              {t(`recoveryChecks.step.${step}`)}
            </li>
          );
        })}
      </ol>
      <dl className="flex flex-col gap-1">
        {a.vm && (
          <Row label={t("recoveryChecks.sheet.vm")}>
            {ended ? (
              a.vm
            ) : (
              <Link
                to={`/vms/${encodeURIComponent(a.vm)}`}
                className="underline-offset-4 hover:underline"
              >
                {a.vm}
              </Link>
            )}
          </Row>
        )}
        {a.guest?.os && <Row label={t("recoveryChecks.sheet.guest")}>{a.guest.os}</Row>}
        {ips.length > 0 && <Row label={t("recoveryChecks.sheet.addresses")}>{ips.join(", ")}</Row>}
        {a.detail && <Row label={t("recoveryChecks.sheet.detail")}>{a.detail}</Row>}
      </dl>
    </div>
  );
}

/**
 * 운영으로 넘기기: 원본 네트워크마다 옮길 네트워크(기본은 원본 — 서버도 같다)를 고르고, 시험 이름을 그대로 쳐서 확인한다. VM은 시험
 * 이름을 그대로 쓰고 꺼진 채 남는다(서버는 이름을 바꾸지 않는다). 바꾼 것만 `networks`로 보낸다.
 */
function PromoteDialog({
  check,
  vm,
  onClose,
}: {
  check: RecoveryCheck;
  vm: string;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const networks = useList("network");
  const sources = promoteSources(check);
  const [targets, setTargets] = useState<Record<string, string>>({});
  const targetOf = (from: string) => targets[from] ?? from;
  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => !open && onClose()}
      title={t("recoveryChecks.promote.title", { vm })}
      description={t("recoveryChecks.promote.description", { vm })}
      confirmLabel={t("recoveryChecks.action.promote")}
      typeToConfirm={check.name}
      onConfirm={async () => {
        const map = Object.fromEntries(
          sources.filter((from) => targetOf(from) !== from).map((from) => [from, targetOf(from)]),
        );
        await call(
          api.POST("/recovery-checks/{key}/actions/promote", {
            params: { path: { key: check.id } },
            body: Object.keys(map).length > 0 ? { networks: map } : {},
          }),
        );
        await refreshChecks(queryClient);
      }}
    >
      {sources.map((from, i) => {
        const id = `promote-net-${i}`;
        const names = new Set([from, ...(networks.data ?? []).map((n) => n.name)]);
        return (
          <div key={from} className="flex flex-col gap-1.5">
            <Label htmlFor={id}>{t("recoveryChecks.promote.networkFor", { name: from })}</Label>
            <NativeSelect
              id={id}
              className="w-full"
              value={targetOf(from)}
              onChange={(e) => setTargets({ ...targets, [from]: e.target.value })}
            >
              {[...names].map((name) => (
                <NativeSelectOption key={name} value={name}>
                  {name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </div>
        );
      })}
    </ConfirmDialog>
  );
}
