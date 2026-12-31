import { useQuery, useQueryClient } from "@tanstack/react-query";
import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, ApiError, call } from "@/api/client";
import { blockedReason, PreviewBody, useCardTitle, warningText } from "@/assistant/ProposalCard";
import { AnswerText } from "@/assistant/text";
import { usePermissions } from "@/auth/usePermissions";
import { useZoned } from "@/backups/BackupGuard";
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
import { errorMessage } from "@/i18n/errors";
import {
  asProposal,
  changesSettings,
  type Preview,
  reasonText,
  type Remediation,
  REMEDIATION_KEY,
  useRemediation,
} from "@/remediations/remediations";
import { StateChip } from "@/remediations/ProposalsView";

/** 조치 제안 하나: 서버의 미리 보기와 승인을 먼저, AI가 쓴 글은 그 아래에 */
export function RemediationSheet({
  remediation: listed,
  onClose,
}: {
  remediation: Remediation;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const r = useRemediation(listed.id).data ?? listed;
  const time = useZoned();
  const { spec, status } = r;
  const { alert } = spec;
  const evidence = new Map((status.evidence ?? []).map((e) => [e.id, e]));
  const facts: [string, React.ReactNode][] = [
    [t("remediation.col.alert"), alert.rule_name],
    [t("remediation.policy"), spec.policy_name],
    ...(status.approvals ?? []).map((a): [string, React.ReactNode] => [
      t("remediation.approvedBy"),
      `${a.name} · ${time(a.at)}`,
    ]),
    ...(status.rejected_by
      ? [[t("remediation.rejectedBy"), status.rejected_by] as [string, React.ReactNode]]
      : []),
  ];
  return (
    <Sheet open onOpenChange={(next) => !next && onClose()}>
      <SheetContent size="xl" className="gap-0 overflow-y-auto">
        <SheetHeader>
          <SheetTitle className="text-lg">
            {t("remediation.titleOf", { name: alert.subject.name })}
          </SheetTitle>
          <SheetDescription>
            {t("remediation.times", { since: time(alert.since), opened: time(spec.opened) })}
          </SheetDescription>
        </SheetHeader>
        <div className="flex flex-col gap-5 px-4 pb-4 text-sm">
          <div className="flex flex-col gap-1.5">
            <span>
              <StateChip remediation={r} />
            </span>
            <p className="text-muted-foreground [overflow-wrap:anywhere]">
              {status.detail && `${reasonText(t, status.detail)} `}
              {t(`remediation.stateHint.${status.state}`)}
            </p>
            {status.task && (
              <Link
                to={`/tasks?task=${encodeURIComponent(status.task)}`}
                className="w-fit underline underline-offset-4"
              >
                {t("assistant.card.seeTask")}
              </Link>
            )}
            {status.state === "unresolved" && changesSettings(r) && (
              <p>
                {t("remediation.undo")}{" "}
                <Link to="/history" className="underline underline-offset-4">
                  {t("nav.history")}
                </Link>
              </p>
            )}
          </div>
          {status.state === "proposed" && <Decision key={r.id} remediation={r} onDone={onClose} />}
          {status.summary && (
            <Section
              level={3}
              title={t("remediation.summary")}
              description={t("remediation.summaryHint")}
            >
              <AnswerText text={status.summary} evidence={evidence} />
            </Section>
          )}
          {!status.summary && (status.needs ?? []).length > 0 && (
            <p className="text-muted-foreground">{t("remediation.summaryHidden")}</p>
          )}
          <dl className="grid gap-x-4 gap-y-1.5 sm:grid-cols-[max-content_1fr]">
            {facts.map(([label, value], i) => (
              <div key={i} className="contents">
                <dt className="text-muted-foreground">{label}</dt>
                <dd className="[overflow-wrap:anywhere]">{value}</dd>
              </div>
            ))}
          </dl>
          {(spec.related ?? []).length > 0 && (
            <Section
              level={3}
              title={t("remediation.related", { count: spec.related_total ?? 0 })}
              description={spec.storm ? t("remediation.stormHint") : undefined}
            >
              <ul className="flex flex-col">
                {(spec.related ?? []).map((a, i) => (
                  <li
                    key={i}
                    className="flex flex-wrap justify-between gap-x-4 border-b py-1.5 last:border-b-0"
                  >
                    <span className="[overflow-wrap:anywhere]">{a.subject.name}</span>
                    <span className="text-muted-foreground [overflow-wrap:anywhere]">
                      {a.rule_name}
                    </span>
                  </li>
                ))}
              </ul>
            </Section>
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
}

/** 승인을 기다리는 조치: 지금 보는 사람의 권한으로 서버가 계산한 미리 보기와 승인·거절 */
function Decision({ remediation: r, onDone }: { remediation: Remediation; onDone(): void }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const opener = useOpener();
  const [dialog, setDialog] = useState<"approve" | "reject">();
  // 확인 대화상자를 연 순간에 본 미리 보기의 지문 — 승인은 사람이 본 그것에 묶인다
  const [shownHash, setShownHash] = useState("");
  const [changed, setChanged] = useState(false);
  const [note, setNote] = useState("");
  const path = { params: { path: { key: r.id } } };
  const key = [...REMEDIATION_KEY, "preview", r.id];
  const preview = useQuery({
    queryKey: key,
    queryFn: () => call(api.GET("/remediations/{key}/preview", path)),
    retry: false,
  });
  const proposal = asProposal(r, preview.data);
  const title = useCardTitle()(proposal);
  const refresh = () =>
    Promise.all(
      ["list", "one"].map((part) =>
        queryClient.invalidateQueries({ queryKey: [...REMEDIATION_KEY, part] }),
      ),
    );
  const approvals = (r.status.approvals ?? []).length;
  const denied = preview.error instanceof ApiError && preview.error.status === 403;
  const warnings = (preview.data?.warnings ?? []).map((w) => warningText(t, w)).filter(Boolean);

  async function approve() {
    try {
      await call(
        api.POST("/remediations/{key}/approve", { ...path, body: { preview_hash: shownHash } }),
      );
    } catch (err) {
      // 그사이 바뀌었다: 서버가 준 새 미리 보기로 바꾸고, 그것을 보고 다시 승인하게 한다
      if (err instanceof ApiError && err.code === "proposal_stale") {
        setChanged(true);
        queryClient.setQueryData(key, err.details as Preview);
        return;
      }
      throw err;
    }
    await refresh();
  }

  return (
    <Section level={3} title={title} description={t("remediation.fromServer")}>
      {changed && (
        <p role="status" className="rounded-md bg-warning-soft px-2.5 py-1.5 text-warning-fg">
          {t("remediation.changed")}
        </p>
      )}
      {preview.isPending && <p className="text-muted-foreground">{t("remediation.previewing")}</p>}
      {preview.isError && (
        <p role="alert" className="text-danger-fg">
          {denied ? t("remediation.denied") : errorMessage(t, preview.error)}
        </p>
      )}
      {preview.isSuccess && <PreviewBody p={proposal} />}
      {warnings.length > 0 && (
        <div className="flex gap-2 rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-warning-fg">
          <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />
          <ul aria-label={t("assistant.card.warnings")} className="flex flex-col gap-0.5">
            {warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        </div>
      )}
      {preview.data?.blocked && (
        <p role="alert" className="text-danger-fg">
          {blockedReason(proposal, t)}
        </p>
      )}
      {r.spec.approvals > 1 && (
        <span>
          <StatusChip tone="info" hint={t("remediation.twoPeople")}>
            {t("remediation.approvals", { done: approvals, need: r.spec.approvals })}
          </StatusChip>
        </span>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={!preview.isSuccess || preview.data.blocked}
          onClick={(e) => {
            setShownHash(preview.data?.preview_hash ?? "");
            opener.from(e.currentTarget, () => setDialog("approve"));
          }}
        >
          {t("remediation.approve")}
        </Button>
        {perms.has("alert.manage") && (
          <Button
            variant="ghost"
            size="sm"
            onClick={(e) => opener.from(e.currentTarget, () => setDialog("reject"))}
          >
            {t("remediation.reject")}
          </Button>
        )}
      </div>
      <ConfirmDialog
        open={dialog === "approve"}
        onOpenChange={(next) => setDialog(next ? "approve" : undefined)}
        returnFocus={opener.ref}
        title={t("remediation.approveTitle", { title })}
        description={t(
          approvals + 1 < r.spec.approvals ? "remediation.approveFirst" : "remediation.approveBody",
        )}
        impact={warnings}
        confirmLabel={t("remediation.approve")}
        onConfirm={approve}
      />
      {dialog === "reject" && (
        <FormDialog
          title={t("remediation.rejectTitle")}
          description={t("remediation.rejectBody")}
          submitLabel={t("remediation.reject")}
          returnFocus={opener.ref}
          onClose={() => setDialog(undefined)}
          onSubmit={async () => {
            await call(api.POST("/remediations/{key}/reject", { ...path, body: { note } }));
            await refresh();
            onDone();
          }}
        >
          <Field id="reject-note" label={t("remediation.note")}>
            {(a11y) => (
              <Input
                id="reject-note"
                autoComplete="off"
                maxLength={500}
                value={note}
                onChange={(e) => setNote(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
        </FormDialog>
      )}
    </Section>
  );
}
