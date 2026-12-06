import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowDownLeft, ArrowUpRight } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { type FleetMoveRow, inDoubt, moveRunning, moveTone, stageOf } from "@/fleet/model";
import { formatBytes, formatStamp } from "@/lib/format";

export const MOVES_KEY = ["fleet-moves"] as const;
/** 진행 중 옮기기를 다시 읽는 간격(진행률·단계) */
const MOVES_REFRESH_MS = 5_000;
/** `force: keep-source`의 확인 글(서버 값 그대로) */
export const KEEP_SOURCE = "keep-source";

/** `GET /fleet/moves`(진행 중 + 지난 30일) */
export function useMoves(enabled = true) {
  return useQuery({
    queryKey: MOVES_KEY,
    queryFn: () => call(api.GET("/fleet/moves")),
    refetchInterval: MOVES_REFRESH_MS,
    enabled,
  });
}

/**
 * 전체 클러스터 › 옮기기(설계 §7.6): 이 클러스터에 들고 나는 클러스터 사이 옮기기 — 진행 중(단계·바이트)과 지난 30일에 끝난 것.
 * `in_doubt`(확정을 보냈는데 대상의 답을 모름 — VM은 어디서도 돌지 않음)는 위 빨간 띠와 "풀기"(대상에 다시 묻기, admin은 묻지
 * 않고 원본 지키기 — 확인 글). 휴대폰은 카드다.
 */
export function MovesPage() {
  const { t } = useTranslation();
  const moves = useMoves();
  const [resolving, setResolving] = useState<FleetMoveRow | null>(null);
  const rows = moves.data ?? [];
  const doubt = rows.filter(inDoubt);
  const running = rows.filter((r) => moveRunning(r) && !inDoubt(r));
  const done = rows.filter((r) => !moveRunning(r));
  return (
    <div className="flex flex-col gap-4">
      <PageHeader nav="/fleet/moves" description={t("fleet.moves.intro")} />
      {!moves.data ? (
        <ListPending error={moves.error} />
      ) : (
        <>
          {doubt.length > 0 && (
            <section
              role="alert"
              aria-labelledby="moves-doubt"
              className="flex flex-col gap-2 rounded-lg border border-danger bg-danger-soft text-danger-fg p-3"
            >
              <h2 id="moves-doubt" className="text-sm font-semibold">
                {t("fleet.moves.doubtTitle", { count: doubt.length })}
              </h2>
              <p className="text-sm">{t("fleet.moves.doubtHint")}</p>
              <ul className="flex flex-col gap-2">
                {doubt.map((row) => (
                  <li
                    key={row.task}
                    className="flex flex-wrap items-center justify-between gap-2 rounded-md border bg-card px-3 py-2 text-sm"
                  >
                    <span className="min-w-0">
                      <Link
                        to={`/vms/${encodeURIComponent(row.name)}`}
                        className="font-medium hover:underline"
                      >
                        {row.name}
                      </Link>{" "}
                      <span className="text-muted-foreground">
                        {t("fleet.moves.toPeer", { peer: row.peer })}
                      </span>
                    </span>
                    <ResolveButton row={row} onResolve={setResolving} />
                  </li>
                ))}
              </ul>
            </section>
          )}
          <Section
            id="moves-running"
            title={t("fleet.moves.running")}
            rows={running}
            empty={t("fleet.moves.noRunning")}
          />
          <Section
            id="moves-done"
            title={t("fleet.moves.done")}
            rows={done}
            empty={t("fleet.moves.noDone")}
          />
        </>
      )}
      {resolving && <ResolveDialog row={resolving} onClose={() => setResolving(null)} />}
    </div>
  );
}

/** 풀기 단추: 그 VM의 `vm.fleet_move`가 있을 때만 */
function ResolveButton({
  row,
  onResolve,
}: {
  row: FleetMoveRow;
  onResolve(row: FleetMoveRow): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const vm = vms.data?.find((v) => v.id === row.vm);
  if (!vm || !perms.has("vm.fleet_move", objectTarget("vm", vm))) return null;
  return (
    <Button type="button" size="sm" variant="outline" onClick={() => onResolve(row)}>
      {t("fleet.moves.resolve")}
    </Button>
  );
}

function Section({
  id,
  title,
  rows,
  empty,
}: {
  id: string;
  title: string;
  rows: readonly FleetMoveRow[];
  empty: string;
}) {
  const { t } = useTranslation();
  const cols = ["vm", "direction", "state", "progress", "started", "finished"] as const;
  return (
    <section aria-labelledby={id} className="flex flex-col gap-2">
      <h2 id={id} className="text-sm font-semibold">
        {title}
      </h2>
      {rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">{empty}</p>
      ) : (
        <>
          <div className="overflow-hidden rounded-lg border max-md:hidden">
            <table className="w-full text-sm">
              <thead className="bg-muted/50 text-left text-xs text-muted-foreground">
                <tr>
                  {cols.map((c) => (
                    <th key={c} scope="col" className="px-3 py-2 font-medium">
                      {t(`fleet.moves.col.${c}`)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {rows.map((row) => (
                  <tr key={row.task} className="border-t align-top">
                    <td className="px-3 py-2">
                      <VmName row={row} />
                    </td>
                    <td className="px-3 py-2">
                      <Direction row={row} />
                    </td>
                    <td className="px-3 py-2">
                      <State row={row} />
                    </td>
                    <td className="px-3 py-2">
                      <Progress row={row} />
                    </td>
                    <td className="px-3 py-2 text-muted-foreground tabular-nums">
                      <Stamp at={row.started_at} />
                    </td>
                    <td className="px-3 py-2 text-muted-foreground tabular-nums">
                      <Stamp at={row.finished_at} />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <ul className="flex flex-col gap-2 md:hidden">
            {rows.map((row) => (
              <li key={row.task} className="flex flex-col gap-1.5 rounded-lg border p-3 text-sm">
                <div className="flex items-center justify-between gap-2">
                  <VmName row={row} />
                  <State row={row} />
                </div>
                <Direction row={row} />
                <Progress row={row} />
                <p className="text-xs text-muted-foreground tabular-nums">
                  <Stamp at={row.started_at} />
                  {row.finished_at !== undefined && (
                    <>
                      {" → "}
                      <Stamp at={row.finished_at} />
                    </>
                  )}
                </p>
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}

function Stamp({ at }: { at: number | undefined }) {
  return <>{at ? formatStamp(new Date(at * 1000)) : "—"}</>;
}

function VmName({ row }: { row: FleetMoveRow }) {
  // 끝난 나감 줄의 VM은 이 클러스터에 없다(이름만)
  return row.direction === "out" && !moveRunning(row) ? (
    <span className="font-medium whitespace-nowrap">{row.name}</span>
  ) : (
    <Link
      to={`/vms/${encodeURIComponent(row.name)}`}
      className="font-medium whitespace-nowrap hover:underline"
    >
      {row.name}
    </Link>
  );
}

function Direction({ row }: { row: FleetMoveRow }) {
  const { t } = useTranslation();
  const Icon = row.direction === "out" ? ArrowUpRight : ArrowDownLeft;
  return (
    <span className="inline-flex items-center gap-1.5">
      <Icon className="size-4 text-muted-foreground" aria-hidden />
      {t(row.direction === "out" ? "fleet.moves.toPeer" : "fleet.moves.fromPeer", {
        peer: row.peer,
      })}
    </span>
  );
}

function State({ row }: { row: FleetMoveRow }) {
  const { t } = useTranslation();
  return (
    <StatusChip tone={moveTone(row)} busy={moveRunning(row) && !inDoubt(row)}>
      {/* 진행 중이면 단계는 진행 칸에 — 칩은 방향만 */}
      {moveRunning(row) && !inDoubt(row)
        ? t(row.direction === "out" ? "fleet.moves.moving" : "fleet.moves.arriving")
        : t(`fleet.moves.state.${row.state}`, { defaultValue: row.state })}
    </StatusChip>
  );
}

function Progress({ row }: { row: FleetMoveRow }) {
  const { t } = useTranslation();
  if (!moveRunning(row)) {
    return row.error ? (
      <span className="text-xs break-words text-destructive">{row.error}</span>
    ) : row.total_bytes ? (
      <span className="text-xs text-muted-foreground">{formatBytes(row.total_bytes)}</span>
    ) : (
      <span className="text-muted-foreground">—</span>
    );
  }
  const stage = stageOf(row.state, row.stage);
  const total = row.total_bytes ?? 0;
  const done = Math.min(row.done_bytes ?? 0, total);
  const percent = total > 0 ? Math.floor((done * 100) / total) : null;
  return (
    <span className="flex min-w-0 flex-col gap-1">
      <span className="text-xs">{t(`fleet.stage.${stage}`, { defaultValue: stage })}</span>
      {stage === "copying-disks" && percent !== null && (
        <span className="flex items-center gap-2">
          <span
            role="progressbar"
            aria-label={t("fleet.moves.copied", { name: row.name })}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={percent}
            className="h-1.5 w-24 overflow-hidden rounded-full bg-muted"
          >
            <span className="block h-full bg-brand" style={{ width: `${percent}%` }} />
          </span>
          <span className="text-xs text-muted-foreground tabular-nums">
            {formatBytes(done)} / {formatBytes(total)}
          </span>
        </span>
      )}
    </span>
  );
}

/**
 * `in_doubt` 풀기(설계 §8.9): 기본은 대상에 다시 묻고 같은 판정(확정이면 원본 정리, 아니면 원본 다시 돌림). admin은 대상에 닿지
 * 않을 때 묻지 않고 원본을 지킬 수 있다 — 대상이 확정했다면 두 벌이 돌므로 확인 글(`keep-source`)을 그대로 적어야 한다.
 */
export function ResolveDialog({ row, onClose }: { row: FleetMoveRow; onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const admin = usePermissions().has("cluster.admin");
  const [force, setForce] = useState(false);
  const [typed, setTyped] = useState("");
  async function submit() {
    const result = await call(
      api.POST("/vms/{key}/fleet-migrate/resolve", {
        params: { path: { key: row.vm } },
        body: force ? { force: KEEP_SOURCE } : {},
      }),
    );
    toast.success(
      t(`fleet.moves.outcome.${result.outcome}`, {
        name: row.name,
        peer: row.peer,
        defaultValue: result.outcome,
      }),
    );
    await queryClient.invalidateQueries({ queryKey: MOVES_KEY });
  }
  return (
    <FormDialog
      title={t("fleet.moves.resolveTitle", { name: row.name })}
      description={t("fleet.moves.resolveDescription", { peer: row.peer })}
      submitLabel={force ? t("fleet.moves.keepSource") : t("fleet.moves.ask", { peer: row.peer })}
      submitDisabled={force && typed !== KEEP_SOURCE}
      onClose={onClose}
      onSubmit={submit}
    >
      <fieldset className="flex flex-col gap-2">
        <legend className="sr-only">{t("fleet.moves.resolveHow")}</legend>
        <label className="flex items-start gap-3 rounded-lg border p-3 text-sm has-[:checked]:border-brand">
          <input
            type="radio"
            name="resolve-how"
            className="mt-1"
            checked={!force}
            onChange={() => setForce(false)}
          />
          <span className="flex flex-col">
            <span className="font-medium">{t("fleet.moves.ask", { peer: row.peer })}</span>
            <span className="text-xs text-muted-foreground">
              {t("fleet.moves.askHint", { peer: row.peer })}
            </span>
          </span>
        </label>
        {admin && (
          <label className="flex items-start gap-3 rounded-lg border p-3 text-sm has-[:checked]:border-brand">
            <input
              type="radio"
              name="resolve-how"
              className="mt-1"
              checked={force}
              onChange={() => setForce(true)}
            />
            <span className="flex flex-col">
              <span className="font-medium">{t("fleet.moves.keepSource")}</span>
              <span className="text-xs text-muted-foreground">
                {t("fleet.moves.keepSourceHint", { peer: row.peer })}
              </span>
            </span>
          </label>
        )}
      </fieldset>
      {force && (
        <div className="flex flex-col gap-1.5">
          <p role="alert" className="text-sm font-medium text-destructive">
            {t("fleet.moves.keepSourceRisk", { peer: row.peer })}
          </p>
          <Label htmlFor="resolve-confirm">
            {t("fleet.moves.typeToConfirm", { text: KEEP_SOURCE })}
          </Label>
          <Input
            id="resolve-confirm"
            autoComplete="off"
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
          />
        </div>
      )}
    </FormDialog>
  );
}
