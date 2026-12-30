import { useQuery } from "@tanstack/react-query";
import { RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { AuditNodeVerify, AuditVerifyState } from "@/api/types";
import { Stamp } from "@/components/Stamp";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { errorMessage } from "@/i18n/errors";
import { stateHint } from "@/stateHints/stateHint";

const TONE: Record<AuditVerifyState, StatusTone> = {
  ok: "success",
  broken: "danger",
  unsupported: "neutral",
  unreachable: "warning",
  disabled: "neutral",
};

function Fact({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 text-[13px]">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </div>
  );
}

/** 노드 하나의 결과: 상태, 기록 수·순번, 대조 기준, 문제 */
function NodeResult({ node }: { node: AuditNodeVerify }) {
  const { t } = useTranslation();
  const checked = node.state === "ok" || node.state === "broken";
  const more = node.problem_count - node.problems.length;
  return (
    <section
      aria-label={node.node}
      data-audit-node={node.node}
      className="flex flex-col gap-2 border-b py-3 last:border-b-0"
    >
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="font-medium">{node.node}</h3>
        <StatusChip
          tone={TONE[node.state]}
          hint={node.state !== "ok" && stateHint(`audit.${node.state}`)}
        >
          {t(`audit.verify.state.${node.state}`)}
        </StatusChip>
      </div>
      {node.error && <p className="text-[13px] text-muted-foreground">{node.error}</p>}
      {checked && (
        <dl className="flex flex-col gap-0.5">
          <Fact label={t("audit.verify.entries")}>{node.entries}</Fact>
          {node.first_seq !== undefined && node.last_seq !== undefined && (
            <Fact label={t("audit.verify.range")}>
              {t("audit.verify.rangeValue", { first: node.first_seq, last: node.last_seq })}
            </Fact>
          )}
          <Fact label={t("audit.verify.anchor")}>
            {node.anchor ? (
              <span className="inline-flex flex-wrap items-baseline gap-x-1.5">
                {t("audit.verify.anchorValue", { seq: node.anchor.seq })}
                {(node.anchor.checked_at ?? 0) > 0 && (
                  <span className="text-muted-foreground">
                    · {t("audit.verify.checkedAt")}{" "}
                    <Stamp time={new Date(node.anchor.checked_at ?? 0)} />
                  </span>
                )}
              </span>
            ) : (
              <span className="text-muted-foreground">{t("audit.verify.noAnchor")}</span>
            )}
          </Fact>
          {(node.keys ?? []).length > 0 && (
            <Fact label={t("audit.verify.key")}>
              {(node.keys ?? []).map((k, i, all) => (
                <span key={k.from_seq} className="block font-mono text-xs break-all">
                  {k.fingerprint}
                  {i < all.length - 1 && (
                    <span className="ml-1.5 font-sans text-muted-foreground">
                      {t("audit.verify.keyOld", { seq: k.from_seq })}
                    </span>
                  )}
                </span>
              ))}
            </Fact>
          )}
          {node.anchor?.failing && (
            <Fact label={t("audit.verify.failing")}>
              {t(`audit.verify.failReason.${node.anchor?.failing.reason}`)}
            </Fact>
          )}
        </dl>
      )}
      {checked && node.starts_after_rotation && (
        <p className="text-[13px] text-muted-foreground">{t("audit.verify.rotated")}</p>
      )}
      {checked && node.unchained > 0 && (
        <p className="text-[13px] text-muted-foreground">
          {t("audit.verify.unchained", { count: node.unchained })}
        </p>
      )}
      {node.problems.length > 0 && (
        <ul aria-label={t("audit.verify.problems")} className="flex flex-col gap-1.5 text-[13px]">
          {node.problems.map((p, i) => (
            <li
              key={i}
              className="rounded-md border border-danger/40 bg-danger-soft/40 px-2 py-1.5"
            >
              <span className="font-medium text-danger-fg">{t(`audit.verify.kind.${p.kind}`)}</span>
              {p.file && (
                <span className="ml-2 font-mono text-xs text-muted-foreground">
                  {p.file}
                  {p.line !== undefined && `:${p.line}`}
                </span>
              )}
              <span className="block break-words text-muted-foreground">{p.message}</span>
            </li>
          ))}
          {more > 0 && (
            <li className="text-muted-foreground">{t("audit.verify.more", { count: more })}</li>
          )}
        </ul>
      )}
    </section>
  );
}

/**
 * 감사 기록 무결성 확인(계획 127-1): 열 때 모든 노드의 해시 사슬을 처음부터 다시 셈한다(`GET /audit/verify` — 몇 초 걸릴 수
 * 있음). 노드마다 상태와 찾은 문제를 보인다.
 */
export function AuditVerifySheet({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const verify = useQuery({
    queryKey: ["audit-verify"],
    queryFn: () => call(api.GET("/audit/verify")),
    // 열 때마다 새로 셈한다(지난 결과를 증거로 보이지 않게).
    gcTime: 0,
    staleTime: 0,
    retry: false,
  });
  const nodes = verify.data?.nodes ?? [];
  const broken = nodes.filter((n) => n.state === "broken").map((n) => n.node);
  // 확인하지 못한 노드(옛 판·연결 안 됨·감사 로그 꺼짐)가 있으면 "모두 온전"이라 하지 않는다.
  const unchecked = nodes
    .filter((n) => n.state !== "ok" && n.state !== "broken")
    .map((n) => n.node);
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="lg" className="gap-0 overflow-y-auto">
        <SheetHeader className="pr-12">
          <SheetTitle>{t("audit.verify.title")}</SheetTitle>
          <SheetDescription>{t("audit.verify.description")}</SheetDescription>
        </SheetHeader>
        <div className="flex flex-col gap-3 px-4 pb-4">
          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={verify.isFetching}
              onClick={() => void verify.refetch()}
            >
              <RefreshCw />
              {t("audit.verify.again")}
            </Button>
          </div>
          {verify.isFetching && (
            <p role="status" className="text-sm text-muted-foreground">
              {t("audit.verify.checking")}
            </p>
          )}
          {verify.isError && (
            <p role="alert" className="text-sm text-destructive">
              {t("audit.verify.failed", { error: errorMessage(t, verify.error) })}
            </p>
          )}
          {verify.isSuccess && !verify.isFetching && (
            <p
              role={broken.length > 0 ? "alert" : "status"}
              className={
                broken.length > 0
                  ? "rounded-md border border-danger/50 bg-danger-soft px-3 py-2 text-sm"
                  : unchecked.length > 0
                    ? "rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm"
                    : "rounded-md border border-success/50 bg-success-soft px-3 py-2 text-sm"
              }
            >
              {broken.length > 0
                ? t("audit.verify.someBroken", { nodes: broken.join(", ") })
                : unchecked.length > 0
                  ? t("audit.verify.partlyChecked", { nodes: unchecked.join(", ") })
                  : t("audit.verify.allOk")}
            </p>
          )}
          {verify.isSuccess && (
            <div>
              {nodes.map((n) => (
                <NodeResult key={n.node} node={n} />
              ))}
            </div>
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
}
