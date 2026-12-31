import { useQueryClient } from "@tanstack/react-query";
import { type ReactNode, type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { useZoned } from "@/backups/BackupGuard";
import { RecoveryPointsDialog } from "@/backups/recovery/RecoveryPointsDialog";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { StateChip } from "@/ransomware/IncidentsView";
import { Choice } from "@/ransomware/PolicyForm";
import {
  type Incident,
  isOpen,
  LEVEL_TONE,
  MAX_NOTE,
  RANSOMWARE_KEY,
  reasonText,
  stateOf,
} from "@/ransomware/ransomware";

type Taken = NonNullable<Incident["status"]["lock"]>;
type Dialog = "contain" | "release" | "close" | "points";

const TAKEN_TONE = { done: "success", skipped: "warning", failed: "danger" } as const;

/** 인시던트 하나: 까닭과 자동 대응의 결과, 사람이 할 복구 순서, 시간 순서의 기록 */
export function IncidentSheet({ incident, onClose }: { incident: Incident; onClose(): void }) {
  const { t } = useTranslation();
  const time = useZoned();
  const perms = usePermissions();
  const vms = useList("vm");
  const queryClient = useQueryClient();
  const [dialog, setDialog] = useState<Dialog>();
  const opener = useOpener();
  const { spec, status } = incident;
  const open = isOpen(incident);
  const act = open && perms.has("backup.lock");
  const state = stateOf(incident);
  const held = state === "held";
  const restrained = held || status.containment?.state === "on";
  const vm = vms.data?.find((v) => v.id === spec.vm);
  const refresh = () => queryClient.invalidateQueries({ queryKey: RANSOMWARE_KEY });
  const show = (which: Dialog) => (e: React.MouseEvent<HTMLElement>) =>
    opener.from(e.currentTarget, () => setDialog(which));
  const path = { params: { path: { key: incident.id } } };
  const taken = (what: "lock" | "snapshot", value: Taken | undefined) => (
    <>
      <dt className="text-muted-foreground">{t(`ransomware.taken.${what}`)}</dt>
      <dd className="flex flex-wrap items-center gap-2 [overflow-wrap:anywhere]">
        {value ? (
          <>
            <StatusChip tone={TAKEN_TONE[value.result]}>
              {t(`ransomware.taken.${value.result}`)}
            </StatusChip>
            {reasonText(t, value.detail)}
          </>
        ) : (
          t(open ? "ransomware.taken.waiting" : "ransomware.taken.none")
        )}
      </dd>
    </>
  );

  return (
    <Sheet open onOpenChange={(next) => !next && onClose()}>
      <SheetContent size="xl" className="gap-0 overflow-y-auto">
        <SheetHeader>
          <SheetTitle className="text-lg">
            {t("ransomware.incidentOf", { name: spec.vm_name })}
          </SheetTitle>
          <SheetDescription>
            {t("ransomware.since", { since: time(spec.since), opened: time(spec.opened_at) })}
          </SheetDescription>
        </SheetHeader>
        <div className="flex flex-col gap-5 px-4 pb-4 text-sm">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="flex flex-wrap items-center gap-1.5">
              <StatusChip
                tone={open ? LEVEL_TONE[status.level] : "neutral"}
                hint={t(`ransomware.levelHint.${status.level}`)}
              >
                {t(`ransomware.level.${status.level}`)}
              </StatusChip>
              <StateChip incident={incident} />
            </span>
            {act && (
              <span className="flex flex-wrap items-center gap-2">
                <Button variant="outline" size="sm" onClick={show("contain")}>
                  {t(held ? "ransomware.contain.approve" : "ransomware.contain.button")}
                </Button>
                {restrained && (
                  <Button variant="outline" size="sm" onClick={show("release")}>
                    {t(held ? "ransomware.release.decline" : "ransomware.release.button")}
                  </Button>
                )}
                <Button variant="outline" size="sm" onClick={show("close")}>
                  {t("ransomware.close.button")}
                </Button>
              </span>
            )}
          </div>
          <dl className="grid gap-x-4 gap-y-1.5 sm:grid-cols-[max-content_1fr]">
            <dt className="text-muted-foreground">{t("ransomware.col.reason")}</dt>
            <dd className="[overflow-wrap:anywhere]">{reasonText(t, status.reason)}</dd>
            {taken("lock", status.lock)}
            {taken("snapshot", status.snapshot)}
            <dt className="text-muted-foreground">{t("ransomware.col.policy")}</dt>
            <dd>{spec.policy_name}</dd>
          </dl>
          {open && (
            <Section level={3} title={t("ransomware.steps.title")}>
              <ol className="flex flex-col gap-3">
                <Step n={1} title={t("ransomware.steps.contain")}>
                  {t(`ransomware.steps.containText.${state}`, { error: status.containment?.error })}
                </Step>
                <Step
                  n={2}
                  title={t("ransomware.steps.test")}
                  action={
                    <Button variant="outline" size="sm" onClick={show("points")}>
                      {t("recoveryChecks.find")}
                    </Button>
                  }
                >
                  {t("ransomware.steps.testText")}
                </Step>
                <Step n={3} title={t("ransomware.steps.restore")}>
                  {t("ransomware.steps.restoreText")}
                </Step>
              </ol>
            </Section>
          )}
          <Section level={3} title={t("ransomware.events")}>
            <ol className="flex flex-col">
              {(status.events ?? []).map((e, i) => (
                <li
                  key={i}
                  className="grid gap-x-4 border-b py-1.5 last:border-b-0 sm:grid-cols-[13rem_1fr]"
                >
                  <span className="text-muted-foreground tabular-nums">{time(e.at)}</span>
                  <span className="flex min-w-0 flex-col [overflow-wrap:anywhere]">
                    <span className="font-medium">
                      {t(`ransomware.event.${e.kind}`)}
                      {e.by && <span className="font-normal text-muted-foreground"> · {e.by}</span>}
                    </span>
                    {e.detail && (
                      <span className="text-muted-foreground">{reasonText(t, e.detail)}</span>
                    )}
                  </span>
                </li>
              ))}
            </ol>
          </Section>
          {vm && (
            <Link to={`/vms/${vm.id}`} className="w-fit underline underline-offset-4">
              {t("ransomware.openVm", { name: vm.name })}
            </Link>
          )}
        </div>
        {dialog === "contain" && (
          <ContainDialog
            incident={incident}
            returnFocus={opener.ref}
            onClose={() => setDialog(undefined)}
            onSubmit={async (body) => {
              await call(
                api.POST("/ransomware-incidents/{key}/actions/contain", { ...path, body }),
              );
              await refresh();
            }}
          />
        )}
        {dialog === "close" && (
          <CloseDialog
            restrained={restrained && !held}
            returnFocus={opener.ref}
            onClose={() => setDialog(undefined)}
            onSubmit={async (body) => {
              await call(api.POST("/ransomware-incidents/{key}/actions/close", { ...path, body }));
              await refresh();
            }}
          />
        )}
        {dialog === "points" && (
          <RecoveryPointsDialog
            vm={vm}
            returnFocus={opener.ref}
            onClose={() => setDialog(undefined)}
          />
        )}
        <ConfirmDialog
          open={dialog === "release"}
          onOpenChange={(next) => setDialog(next ? "release" : undefined)}
          returnFocus={opener.ref}
          title={t(held ? "ransomware.release.declineTitle" : "ransomware.release.title", {
            name: spec.vm_name,
          })}
          description={t(
            held ? "ransomware.release.declineDescription" : "ransomware.release.description",
          )}
          confirmLabel={t(held ? "ransomware.release.decline" : "ransomware.release.button")}
          onConfirm={async () => {
            await call(api.POST("/ransomware-incidents/{key}/actions/release", path));
            await refresh();
          }}
        />
      </SheetContent>
    </Sheet>
  );
}

function Step({
  n,
  title,
  action,
  children,
}: {
  n: number;
  title: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <li className="flex gap-3">
      <span
        aria-hidden
        className="flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-semibold"
      >
        {n}
      </span>
      <div className="flex min-w-0 flex-col items-start gap-1.5">
        <span className="font-medium">{title}</span>
        <p className="text-muted-foreground [overflow-wrap:anywhere]">{children}</p>
        {action}
      </div>
    </li>
  );
}

/** VM 격리: 무엇을 막을지 고른다(승인할 때는 정책이 정한 것이 골라져 있다). */
function ContainDialog({
  incident,
  returnFocus,
  onClose,
  onSubmit,
}: {
  incident: Incident;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onSubmit(body: { isolate: boolean; limit_writes: boolean }): Promise<void>;
}) {
  const { t } = useTranslation();
  const now = incident.status.containment;
  const [isolate, setIsolate] = useState(now?.isolate ?? true);
  const [limitWrites, setLimitWrites] = useState(now?.limit_writes ?? false);
  return (
    <FormDialog
      title={t("ransomware.contain.title", { name: incident.spec.vm_name })}
      description={t("ransomware.contain.description")}
      submitLabel={t("ransomware.contain.button")}
      submitDisabled={!isolate && !limitWrites}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={() => onSubmit({ isolate, limit_writes: limitWrites })}
    >
      <Choice
        id="contain-isolate"
        label={t("ransomware.does.isolate")}
        help={t("ransomware.form.isolateHelp")}
        checked={isolate}
        onChange={setIsolate}
      />
      <Choice
        id="contain-limit"
        label={t("ransomware.does.limitWrites")}
        help={t("ransomware.form.limitWritesHelp")}
        checked={limitWrites}
        onChange={setLimitWrites}
      />
    </FormDialog>
  );
}

/** 인시던트 종료: 오탐이면 이 VM의 같은 양의 쓰기를 30일 동안 다시 알리지 않는다. */
function CloseDialog({
  restrained,
  returnFocus,
  onClose,
  onSubmit,
}: {
  /** 지금 격리되어 있어 닫으면 풀린다 */
  restrained: boolean;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onSubmit(body: { false_alarm: boolean; note: string }): Promise<void>;
}) {
  const { t } = useTranslation();
  const [falseAlarm, setFalseAlarm] = useState(false);
  const [note, setNote] = useState("");
  return (
    <FormDialog
      title={t("ransomware.close.title")}
      description={t(
        restrained ? "ransomware.close.descriptionContained" : "ransomware.close.description",
      )}
      submitLabel={t("ransomware.close.button")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={() => onSubmit({ false_alarm: falseAlarm, note })}
    >
      <Choice
        id="close-false-alarm"
        label={t("ransomware.close.falseAlarm")}
        help={t("ransomware.close.falseAlarmHelp")}
        checked={falseAlarm}
        onChange={setFalseAlarm}
      />
      <Field id="close-note" label={t("ransomware.close.note")}>
        {(a11y) => (
          <Input
            id="close-note"
            autoComplete="off"
            maxLength={MAX_NOTE}
            value={note}
            onChange={(e) => setNote(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </FormDialog>
  );
}
