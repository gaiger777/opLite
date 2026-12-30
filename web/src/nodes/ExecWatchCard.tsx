// 노드 개요의 "실행 파일 감시" 카드(계획 170): 믿는 꾸러미의 것도 승인한 것도 아닌 파일(고른 것이나 모두를 해시로 승인), 승인한 파일
// (거두기). `watch`는 서버의 뷰가 더한 것이다(`NodeOverview`가 거르고 넘긴다). 막지 않는다 — 알리기만 한다.
import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLocation } from "react-router";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { EXEC_WATCH_ID, shortHex, trustKey, useNodeTrust } from "@/nodes/trust";
import { stateHint } from "@/stateHints/stateHint";

type Watch = components["schemas"]["NodeExecWatch"];

/** 커널 기록이 이만큼 쌓이면 알린다(줄마다 커널 메모리 수백 바이트) */
const MANY_ENTRIES = 100_000;

export function ExecWatchCard({ node, watch }: { node: Node; watch: Watch }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const admin = usePermissions().has("cluster.admin");
  const trust = useNodeTrust(node, true);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [approving, setApproving] = useState(false);
  const [allNodes, setAllNodes] = useState(false);
  const [revoking, setRevoking] = useState<string | null>(null);
  const n = (key: string, values?: Record<string, unknown>) => t(`nodes.exec.${key}`, values);

  const log = trust.data?.exec_log;
  const broken = log?.state === "mismatch" || log?.state === "unanswered";
  const approved = trust.data?.approved_files ?? [];
  // 노드는 1분마다 다시 본다: 방금 승인한 것은 바로 뺀다.
  const done = new Set(approved.map((f) => f.sha256));
  const unknown = (watch.unknown ?? []).filter((f) => !done.has(f.sha256));
  const total = watch.unknown_total - ((watch.unknown ?? []).length - unknown.length);
  const files = unknown.filter((f) => picked.has(f.sha256));
  const pick = (hash: string, on: boolean) => {
    const next = new Set(picked);
    if (on) next.add(hash);
    else next.delete(hash);
    setPicked(next);
  };
  const reload = () => queryClient.invalidateQueries({ queryKey: trustKey(node.id) });
  // 진단에서 `#exec-watch`로 왔으면 이 구획을 보인다(목록을 읽은 뒤에 — 그 전에는 높이가 바뀐다).
  const card = useRef<HTMLDivElement>(null);
  const aimed = useLocation().hash === `#${EXEC_WATCH_ID}` && !trust.isPending;
  useEffect(() => {
    if (aimed) card.current?.scrollIntoView?.({ block: "start" });
  }, [aimed]);

  return (
    <div ref={card} id={EXEC_WATCH_ID} className="scroll-mt-16">
      <Section
        title={n("title")}
        card
        actions={
          admin &&
          unknown.length > 0 && (
            <Button
              variant="outline"
              size="sm"
              disabled={files.length === 0}
              onClick={() => {
                setAllNodes(false);
                setApproving(true);
              }}
            >
              {n("approve", { count: files.length })}
            </Button>
          )
        }
      >
        <div className="flex flex-col gap-2 text-[13px]" data-exec-watch={watch.state}>
          <p className="flex min-w-0 flex-wrap items-center gap-2">
            <StatusChip
              tone={
                watch.state !== "active"
                  ? watch.state === "unsupported"
                    ? "neutral"
                    : "warning"
                  : total > 0
                    ? "warning"
                    : "success"
              }
              hint={
                watch.state !== "active"
                  ? stateHint(`watch.${watch.state}`)
                  : total > 0 && stateHint("watch.unknown")
              }
            >
              {watch.state !== "active"
                ? n(`state.${watch.state}`)
                : total > 0
                  ? n("unknown", { count: total })
                  : n("clean")}
            </StatusChip>
            {watch.reason && (
              <span className="min-w-0 break-words text-muted-foreground">{watch.reason}</span>
            )}
          </p>
          {trust.data && (
            <p
              className="flex min-w-0 flex-wrap items-center gap-2"
              data-exec-log={log?.state ?? ""}
            >
              <StatusChip
                tone={broken ? "danger" : log?.state === "verified" ? "success" : "neutral"}
              >
                {n(`log.${log?.state ?? "none"}`)}
              </StatusChip>
              <span className="min-w-0 break-keep text-muted-foreground">
                {log?.reason ?? (log ? n("logHint") : n("logNone"))}
              </span>
            </p>
          )}
          {watch.entries >= MANY_ENTRIES && (
            <p role="note" className="break-keep text-warning-fg">
              {n("manyEntries", { count: watch.entries })}
            </p>
          )}
          {unknown.length > 0 && (
            <div className="overflow-x-auto">
              <table className="w-full" aria-label={n("unknownTitle")}>
                <thead>
                  <tr className="border-b text-left text-xs whitespace-nowrap text-muted-foreground">
                    {admin && (
                      <th scope="col" className="w-8 py-1.5">
                        <Checkbox
                          aria-label={n("pickAll")}
                          checked={files.length === unknown.length}
                          onCheckedChange={(v) =>
                            setPicked(new Set(v === true ? unknown.map((f) => f.sha256) : []))
                          }
                        />
                      </th>
                    )}
                    <th scope="col" className="py-1.5 pr-3 font-medium">
                      {n("file")}
                    </th>
                    <th scope="col" className="py-1.5 pr-3 font-medium">
                      SHA-256
                    </th>
                    <th scope="col" className="py-1.5 font-medium">
                      {n("firstSeen")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {unknown.map((f) => (
                    <tr key={f.sha256} className="border-b align-baseline">
                      {admin && (
                        <td className="py-1.5">
                          <Checkbox
                            aria-label={n("pick", { path: f.path })}
                            checked={picked.has(f.sha256)}
                            onCheckedChange={(v) => pick(f.sha256, v === true)}
                          />
                        </td>
                      )}
                      <td className="py-1.5 pr-3 font-mono text-xs break-all">{f.path}</td>
                      <td className="py-1.5 pr-3 font-mono text-xs" title={f.sha256}>
                        {shortHex(f.sha256)}
                      </td>
                      <td className="py-1.5 whitespace-nowrap">
                        <Stamp time={new Date(f.first_seen)} className="text-[13px]" />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {total > unknown.length && (
                <p className="pt-1.5 text-muted-foreground">
                  {n("more", { count: total - unknown.length })}
                </p>
              )}
            </div>
          )}
          {approved.length > 0 && (
            <details>
              <summary className="cursor-pointer text-muted-foreground">
                {n("approvedTitle", { count: approved.length })}
              </summary>
              <ul className="flex flex-col">
                {approved.map((f) => (
                  <li key={f.sha256} className="flex items-center gap-3 border-b py-1">
                    <span className="min-w-0 flex-1 font-mono text-xs break-all" title={f.sha256}>
                      {f.path || f.sha256}
                    </span>
                    <span className="whitespace-nowrap text-muted-foreground">{f.approved_by}</span>
                    {admin && (
                      <Button
                        size="sm"
                        variant="ghost"
                        aria-label={n("revokeOf", { path: f.path || f.sha256 })}
                        onClick={() => setRevoking(f.sha256)}
                      >
                        {n("revoke")}
                      </Button>
                    )}
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
        <ConfirmDialog
          open={approving}
          onOpenChange={setApproving}
          title={n("approveTitle", { count: files.length })}
          description={n("approveDescription")}
          confirmLabel={n("approveConfirm")}
          impact={files.map((f) => f.path)}
          onConfirm={async () => {
            await call(
              api.POST("/nodes/{key}/trust/files", {
                params: { path: { key: node.id } },
                body: {
                  files: files.map(({ sha256, path }) => ({ sha256, path })),
                  all_nodes: allNodes,
                },
              }),
            );
            setPicked(new Set());
            await reload();
          }}
        >
          <div className="flex items-center gap-2 text-[13px]">
            <Checkbox
              id="exec-all-nodes"
              checked={allNodes}
              onCheckedChange={(v) => setAllNodes(v === true)}
            />
            <Label htmlFor="exec-all-nodes">{n("allNodes")}</Label>
          </div>
        </ConfirmDialog>
        <ConfirmDialog
          open={revoking !== null}
          onOpenChange={(open) => !open && setRevoking(null)}
          title={n("revokeTitle")}
          description={n("revokeDescription")}
          confirmLabel={n("revoke")}
          onConfirm={async () => {
            await call(
              api.DELETE("/nodes/{key}/trust/files/{sha256}", {
                params: { path: { key: node.id, sha256: revoking ?? "" } },
              }),
            );
            await reload();
          }}
        />
      </Section>
    </div>
  );
}
