// 노드 보안 탭의 "실행 파일 감시"(계획 170): 믿는 꾸러미의 것도 승인한 것도 아닌 파일을 폴더로 묶어 보이고(고른 것을 해시로 승인),
// 승인한 파일은 접어 둔다(거두기). `watch`는 서버의 뷰가 더한 것이다(`useExecWatch`). 막지 않는다 — 알리기만 한다.
import { useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { ChevronRight, Search } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLocation } from "react-router";

import { api, call } from "@/api/client";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  EXEC_WATCH_ID,
  type ExecWatch,
  fileGroups,
  shortHex,
  trustKey,
  type UnknownFile,
  useNodeTrust,
} from "@/nodes/trust";
import { stateHint } from "@/stateHints/stateHint";

/** 커널 기록이 이만큼 쌓이면 알린다(줄마다 커널 메모리 수백 바이트) */
const MANY_ENTRIES = 100_000;
/** 목록의 파일이 이보다 적으면 폴더를 펼쳐 둔다 */
const FEW_FILES = 10;

/** 감시 상태 한 칸: 모르는 파일의 수나 감시하지 못함(까닭은 풍선 글) */
export function ExecWatchChip({ watch, total }: { watch: ExecWatch; total: number }) {
  const { t } = useTranslation();
  if (watch.state !== "active") {
    return (
      <StatusChip
        tone={watch.state === "unsupported" ? "neutral" : "warning"}
        hint={stateHint(`watch.${watch.state}`)}
      >
        {t(`nodes.exec.state.${watch.state}`)}
      </StatusChip>
    );
  }
  return total > 0 ? (
    <StatusChip tone="warning" hint={stateHint("watch.unknown")}>
      {t("nodes.exec.unknown", { count: total })}
    </StatusChip>
  ) : (
    <StatusChip tone="success">{t("nodes.exec.clean")}</StatusChip>
  );
}

export function ExecWatchCard({ node, watch }: { node: Node; watch: ExecWatch }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const admin = usePermissions().has("cluster.admin");
  const trust = useNodeTrust(node, true);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [query, setQuery] = useState("");
  const [toggled, setToggled] = useState<ReadonlySet<string>>(new Set());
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
  const q = query.trim().toLowerCase();
  const groups = fileGroups(watch, done).flatMap((g) => {
    const shown = g.files.filter((f) => f.path.toLowerCase().includes(q) || f.sha256.startsWith(q));
    return q === "" ? [g] : shown.length > 0 ? [{ ...g, files: shown }] : [];
  });
  // 폴더마다 일부만 오므로 "전체"는 지금 보이는(검색하면 맞는) 파일이다.
  const listed = groups.flatMap((g) => g.files);
  const chosen = listed.filter((f) => picked.has(f.sha256)).length;
  const pick = (of: UnknownFile[], on: boolean) => {
    const next = new Set(picked);
    for (const f of of) {
      if (on) next.add(f.sha256);
      else next.delete(f.sha256);
    }
    setPicked(next);
  };
  const isOpen = (folder: string) =>
    q !== "" || toggled.has(folder) !== unknown.length <= FEW_FILES;
  const toggle = (folder: string) => {
    const next = new Set(toggled);
    if (!next.delete(folder)) next.add(folder);
    setToggled(next);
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
              {files.length === 0 ? n("approveNone") : n("approve", { count: files.length })}
            </Button>
          )
        }
      >
        <div className="flex flex-col gap-3 text-[13px]" data-exec-watch={watch.state}>
          <div className="flex min-w-0 flex-wrap items-center gap-x-6 gap-y-2">
            <p className="flex min-w-0 flex-wrap items-center gap-2">
              <ExecWatchChip watch={watch} total={total} />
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
          </div>
          {watch.entries >= MANY_ENTRIES && (
            <p role="note" className="break-keep text-warning-fg">
              {n("manyEntries", { count: watch.entries })}
            </p>
          )}
          {unknown.length > 0 && (
            <>
              <ul className="flex list-disc flex-col gap-0.5 pl-5 break-keep">
                {["own", "build", "strange"].map((k) => (
                  <li key={k}>{n(`todo.${k}`)}</li>
                ))}
              </ul>
              <div className="relative w-full max-w-sm">
                <Search
                  aria-hidden
                  className="absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
                />
                <Input
                  type="search"
                  value={query}
                  aria-label={n("search")}
                  placeholder={n("search")}
                  className="pl-8"
                  onChange={(e) => setQuery(e.target.value)}
                />
              </div>
              {admin && listed.length > 0 && (
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                  <Checkbox
                    id="exec-pick-all"
                    checked={chosen === listed.length ? true : chosen > 0 && "indeterminate"}
                    onCheckedChange={(v) => pick(listed, v === true)}
                  />
                  <Label htmlFor="exec-pick-all" className="font-medium">
                    {n("pickAll")}
                  </Label>
                  {total > unknown.length && (
                    <span className="break-keep text-muted-foreground">
                      {n("pickRest", { count: total - unknown.length })}
                    </span>
                  )}
                  <span className="ml-auto text-muted-foreground tabular-nums">
                    {n("picked", { chosen, count: listed.length })}
                  </span>
                </div>
              )}
              {groups.length === 0 ? (
                <p className="text-muted-foreground">{n("noMatch")}</p>
              ) : (
                <ul aria-label={n("unknownTitle")} className="flex flex-col divide-y border-y">
                  {groups.map((g) => (
                    <FolderRow
                      key={g.folder}
                      {...g}
                      open={isOpen(g.folder)}
                      searching={q !== ""}
                      picked={picked}
                      onToggle={() => toggle(g.folder)}
                      onPick={admin ? pick : undefined}
                    />
                  ))}
                </ul>
              )}
            </>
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

/** 폴더 한 줄: 파일 수와 고르기, 누르면 그 폴더의 파일(경로·처음 본 때·해시) */
function FolderRow({
  folder,
  count,
  files,
  open,
  searching,
  picked,
  onToggle,
  onPick,
}: {
  folder: string;
  count: number;
  files: UnknownFile[];
  open: boolean;
  searching: boolean;
  picked: ReadonlySet<string>;
  onToggle(): void;
  onPick?: (files: UnknownFile[], on: boolean) => void;
}) {
  const { t } = useTranslation();
  const n = (key: string, values?: Record<string, unknown>) => t(`nodes.exec.${key}`, values);
  const chosen = files.filter((f) => picked.has(f.sha256)).length;
  // 폴더 아래의 이름만(맨 위 묶음은 경로 전체)
  const base = folder === "/" ? "" : `${folder}/`;
  return (
    <li>
      <div className="flex items-center gap-3 py-1.5">
        {onPick && (
          <Checkbox
            aria-label={n("pickFolder", { folder })}
            disabled={files.length === 0}
            checked={
              files.length > 0 && chosen === files.length ? true : chosen > 0 && "indeterminate"
            }
            onCheckedChange={(v) => onPick(files, v === true)}
          />
        )}
        <button
          type="button"
          aria-expanded={open}
          onClick={onToggle}
          className="flex min-w-0 flex-1 items-center gap-2 rounded text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <ChevronRight
            aria-hidden
            className={cn("size-4 shrink-0 text-muted-foreground", open && "rotate-90")}
          />
          <span className="min-w-0 truncate font-mono text-[13px] font-medium" title={folder}>
            {folder}
          </span>{" "}
          <span className="ml-auto whitespace-nowrap text-muted-foreground tabular-nums">
            {n("files", { count: searching ? files.length : count })}
          </span>
        </button>
      </div>
      {open && (
        <ul className={cn("flex flex-col pb-2", onPick ? "pl-7" : "pl-6")}>
          {files.map((f) => (
            <li
              key={f.sha256}
              className="flex flex-wrap items-baseline gap-x-4 gap-y-0.5 py-1 sm:flex-nowrap"
            >
              <span className="flex min-w-0 flex-1 basis-full items-baseline gap-2 sm:basis-0">
                {onPick && (
                  <Checkbox
                    className="self-center"
                    aria-label={n("pick", { path: f.path })}
                    checked={picked.has(f.sha256)}
                    onCheckedChange={(v) => onPick([f], v === true)}
                  />
                )}
                <span className="min-w-0 font-mono text-xs break-all" title={f.path}>
                  {f.path.slice(base.length)}
                </span>
              </span>
              <span
                className="font-mono text-xs whitespace-nowrap text-muted-foreground"
                title={`SHA-256 ${f.sha256}`}
              >
                {shortHex(f.sha256, 6)}
              </span>
              <span className="text-xs whitespace-nowrap text-muted-foreground">
                {n("firstSeen")} <Stamp time={new Date(f.first_seen)} />
              </span>
            </li>
          ))}
          {!searching && count > files.length && (
            <li className="py-1 break-keep text-muted-foreground">
              {n("more", { count: count - files.length })}
            </li>
          )}
        </ul>
      )}
    </li>
  );
}
