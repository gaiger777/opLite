// 노드 개요의 "호스트 신뢰" 카드(계획 105 §5): 판정 칩·까닭·마지막 검사·마지막 quote·AK 지문·승인, 노드의 커널 무결성 사실
// (TPM·측정 부팅·IMA·lockdown·모듈 서명), "PCR 비교" 서랍(승인 값과 지금 값, 바뀐 줄 강조), 루트 `cluster.admin`만 보는 "승인…"
// (노드 이름을 다시 쳐야 함 — `POST /nodes/{key}/trust/approve {confirm}`)과 "승인 거두기…"(`DELETE`). 노드가 기능 `host-trust`를
// 알 때만 그린다(부르는 쪽이 거른다).
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { FactsLine } from "@/components/FactsLine";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import {
  shortHex,
  TRUST_LIST_KEY,
  trustKey,
  type TrustView,
  useNodeTrust,
  VERDICT_TONE,
} from "@/nodes/trust";
import { stateHint } from "@/stateHints/stateHint";
import { containerReason } from "@/vms/container";

type Security = components["schemas"]["NodeSecurity"];

/** 노드가 알린 커널 무결성 사실(모두 없을 수 있다 — 옛 노드·못 읽음) */
function IntegrityFacts({ node }: { node: Node }) {
  const { t } = useTranslation();
  const s: Partial<Security> = node.status.security ?? {};
  const f = (key: string, values?: Record<string, unknown>) =>
    t(`nodes.trust.facts.${key}`, values);
  const yesNo = (v: boolean | undefined) => (v === undefined ? undefined : f(v ? "yes" : "no"));
  const tpm = s.tpm
    ? s.tpm.present
      ? f("tpmVersion", { version: s.tpm.version ?? "?" })
      : f("no")
    : undefined;
  const facts = [
    { label: f("tpm"), value: tpm, showLabel: true },
    { label: f("measuredBoot"), value: yesNo(s.measured_boot), showLabel: true },
    { label: f("ima"), value: s.ima && f(`imaMode.${s.ima}`), showLabel: true },
    { label: f("lockdown"), value: s.kernel_lockdown, showLabel: true },
    { label: f("moduleSig"), value: yesNo(s.module_sig_enforce), showLabel: true },
  ];
  return <FactsLine facts={facts} className="text-[13px]" />;
}

/** 이름 · 값 한 줄 */
function Row({ name, children }: { name: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[8rem_minmax(0,1fr)] items-baseline gap-x-3 py-0.5 text-[13px]">
      <dt className="text-muted-foreground">{name}</dt>
      <dd className="min-w-0 truncate">{children}</dd>
    </div>
  );
}

const stamp = (ms: number | undefined) =>
  ms === undefined ? "—" : <Stamp time={new Date(ms)} className="text-[13px]" />;

export function NodeTrustCard({ node }: { node: Node }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const admin = usePermissions().has("cluster.admin");
  const trust = useNodeTrust(node, true);
  const containers = node.status.containers;
  const [dialog, setDialog] = useState<"approve" | "revoke" | "pcrs" | null>(null);
  const [accept, setAccept] = useState(false);
  const n = (key: string, values?: Record<string, unknown>) => t(`nodes.trust.${key}`, values);
  const view = trust.data;

  const store = (updated: TrustView | null) => {
    if (updated) {
      queryClient.setQueryData(trustKey(node.id), updated);
    } else {
      void queryClient.invalidateQueries({ queryKey: trustKey(node.id) });
    }
    // 목록 열만(접두가 같은 이 노드의 뷰는 방금 넣은 값을 지킨다)
    void queryClient.invalidateQueries({ queryKey: TRUST_LIST_KEY, exact: true });
  };

  const off = view?.mode === "off";
  // 키는 증명됐는데 제조사를 모르는 TPM(계획 168): 관리자가 알고 받아들여야 승인된다. 옛 서버는 까닭을 알리지 않는다.
  const unverified = view?.key_proven === true && view.tpm_unverified_reason !== undefined;
  return (
    <Section
      title={n("title")}
      card
      actions={
        view &&
        view.pcrs.length > 0 && (
          <Button variant="ghost" size="sm" onClick={() => setDialog("pcrs")}>
            {n("comparePcrs")}
          </Button>
        )
      }
    >
      <div className="flex flex-col gap-2" data-node-trust={node.name}>
        {!view ? (
          <p className="text-[13px] text-muted-foreground">
            {trust.isError ? n("loadFailed") : t("common.loading")}
          </p>
        ) : off ? (
          <p className="text-[13px] text-muted-foreground">
            {n("off")}{" "}
            {admin && (
              <Link to="/settings#card-host-trust" className="underline underline-offset-2">
                {n("toSettings")}
              </Link>
            )}
          </p>
        ) : (
          <>
            <p className="flex min-w-0 flex-wrap items-center gap-2 text-[13px]">
              <StatusChip
                tone={VERDICT_TONE[view.verdict]}
                hint={view.verdict !== "trusted" && stateHint(`trust.${view.verdict}`)}
              >
                {n(`verdict.${view.verdict}`)}
              </StatusChip>
              {view.reason && (
                <span className="min-w-0 break-words text-muted-foreground">{view.reason}</span>
              )}
            </p>
            <dl className="flex flex-col">
              <Row name={n("checkedAt")}>{stamp(view.checked_at)}</Row>
              <Row name={n("lastQuoteAt")}>{stamp(view.last_quote_at)}</Row>
              <Row name={n("akFingerprint")}>
                {view.ak_fingerprint ? (
                  <span className="font-mono text-xs" title={view.ak_fingerprint}>
                    {shortHex(view.ak_fingerprint)}
                  </span>
                ) : (
                  "—"
                )}
              </Row>
              {view.key_proven !== undefined && (
                <>
                  <Row name={n("tpmKey")}>{n(view.key_proven ? "keyProven" : "keyPending")}</Row>
                  {view.key_proven && (
                    <Row name={n("tpmMaker")}>
                      <span title={view.tpm_unverified_reason}>
                        {n(view.tpm_verified ? "makerVerified" : "makerUnverified")}
                      </span>
                    </Row>
                  )}
                </>
              )}
              <Row name={n("approval")}>
                {view.approved ? (
                  <span className="inline-flex flex-wrap items-baseline gap-x-1.5">
                    {n("approvedBy", { user: view.approved.approved_by })}
                    {stamp(view.approved.approved_at)}
                  </span>
                ) : (
                  <span className="text-muted-foreground">{n("notApproved")}</span>
                )}
              </Row>
            </dl>
            {admin && (
              <div className="flex flex-wrap gap-2">
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    setAccept(false);
                    setDialog("approve");
                  }}
                >
                  {n(view.approved ? "reapprove" : "approve")}
                </Button>
                {view.approved && (
                  <Button size="sm" variant="ghost" onClick={() => setDialog("revoke")}>
                    {n("revoke")}
                  </Button>
                )}
              </div>
            )}
          </>
        )}
        <IntegrityFacts node={node} />
        {containers?.reason && (
          <p className="text-[13px] break-words">
            {n("containersBlocked", { reason: containerReason(t, containers.reason) })}
          </p>
        )}
        {containers?.isolation?.reason && (
          <p className="text-[13px] break-words">
            {n("isolationBlocked", { reason: containerReason(t, containers.isolation.reason) })}
          </p>
        )}
        {containers?.isolation?.emulated && (
          <p className="text-[13px] text-warning-fg">{n("isolationEmulated")}</p>
        )}
        {containers?.no_selinux && <p className="text-[13px]">{n("containersNoSelinux")}</p>}
        <p className="text-xs text-muted-foreground">{n("containers")}</p>
      </div>
      {view && dialog === "pcrs" && <PcrDrawer view={view} onClose={() => setDialog(null)} />}
      <ConfirmDialog
        open={dialog === "approve"}
        onOpenChange={(open) => setDialog(open ? "approve" : null)}
        title={n("approveTitle", { name: node.name })}
        description={n("approveDescription")}
        confirmLabel={n("approveConfirm")}
        typeToConfirm={node.name}
        confirmDisabled={unverified && !accept}
        onConfirm={async () => {
          store(
            await call(
              api.POST("/nodes/{key}/trust/approve", {
                params: { path: { key: node.id } },
                body: { confirm: node.name, ...(unverified && { accept_unverified_tpm: accept }) },
              }),
            ),
          );
        }}
      >
        {view?.ak_fingerprint && (
          <p className="text-[13px] text-muted-foreground">
            {n("approveKey")}{" "}
            <span className="font-mono text-xs break-all text-foreground">
              {view.ak_fingerprint}
            </span>
          </p>
        )}
        {unverified && (
          <div className="flex flex-col gap-1 text-[13px]">
            <div className="flex items-center gap-2">
              <Checkbox
                id="trust-accept-unverified"
                checked={accept}
                aria-describedby="trust-accept-why"
                onCheckedChange={(v) => setAccept(v === true)}
              />
              <Label htmlFor="trust-accept-unverified">{n("acceptUnverified")}</Label>
            </div>
            <p id="trust-accept-why" className="break-keep text-muted-foreground">
              {n("acceptWhy")}
            </p>
          </div>
        )}
      </ConfirmDialog>
      <ConfirmDialog
        open={dialog === "revoke"}
        onOpenChange={(open) => setDialog(open ? "revoke" : null)}
        title={n("revokeTitle", { name: node.name })}
        description={n("revokeDescription")}
        impact={view?.required_vms ? [n("revokeImpact", { count: view.required_vms })] : undefined}
        confirmLabel={n("revokeConfirm")}
        onConfirm={async () => {
          await call(
            api.DELETE("/nodes/{key}/trust/approve", { params: { path: { key: node.id } } }),
          );
          store(null);
        }}
      />
    </Section>
  );
}

/** "PCR 비교" 서랍: 번호 · 승인 값 · 지금 값(바뀐 줄은 위험 색과 "바뀜") */
export function PcrDrawer({ view, onClose }: { view: TrustView; onClose(): void }) {
  const { t } = useTranslation();
  const n = (key: string, values?: Record<string, unknown>) => t(`nodes.trust.${key}`, values);
  const hex = (value: string | undefined) =>
    value ? (
      <span className="font-mono text-xs break-all" title={value}>
        {value}
      </span>
    ) : (
      <span className="text-muted-foreground">—</span>
    );
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="lg" className="gap-0 overflow-y-auto">
        <SheetHeader className="pr-12">
          <SheetTitle>{n("pcrsTitle", { name: view.node })}</SheetTitle>
          <SheetDescription>{n("pcrsDescription")}</SheetDescription>
        </SheetHeader>
        <div className="px-4 pb-4">
          <table className="w-full text-sm" aria-label={n("pcrsTitle", { name: view.node })}>
            <thead>
              <tr className="border-b text-left text-xs text-muted-foreground">
                <th scope="col" className="w-14 py-2 pr-2 font-medium">
                  {n("pcr")}
                </th>
                <th scope="col" className="py-2 pr-2 font-medium">
                  {n("approvedValue")}
                </th>
                <th scope="col" className="py-2 font-medium">
                  {n("currentValue")}
                </th>
              </tr>
            </thead>
            <tbody>
              {view.pcrs.map((row) => (
                <tr
                  key={row.index}
                  data-pcr={row.index}
                  data-changed={row.changed || undefined}
                  className={
                    row.changed ? "border-b bg-danger-soft align-top" : "border-b align-top"
                  }
                >
                  <th scope="row" className="py-2 pr-2 text-left font-medium tabular-nums">
                    {row.index}
                    {row.changed && (
                      <StatusChip tone="danger" className="mt-1">
                        {n("changed")}
                      </StatusChip>
                    )}
                  </th>
                  <td className="py-2 pr-2">{hex(row.approved)}</td>
                  <td className="py-2">{hex(row.current)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </SheetContent>
    </Sheet>
  );
}
