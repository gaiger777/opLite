import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Eye, ListTree, Plus } from "lucide-react";
import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { HaCheck } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { ListPending } from "@/components/ListPending";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { RowActions, useOpener } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DEFAULT_GRACE_SECS,
  defaultAction,
  isWhenCheck,
  targetText,
  useRuleBuilderMissing,
} from "@/ha-checks/checks";
import { conditionLine } from "@/ha-checks/haTree";
import { type CreateParams, useCreateParam } from "@/lib/createParam";
import { loadRuleStrings } from "@/rules/strings";

/** 검사 목록의 캐시 키. HA 검사는 watch 종류가 아니어서(옛 API 노드의 404) 바꾼 뒤 다시 읽는다. */
const CHECKS_KEY = ["ha-checks"] as const;

// 만들기·고치기 작성기(만들기 개편 CX-6 — 작성기 조각과 문구는 처음 열 때)
const CheckCreate = lazy(() => import("@/backups/create/load").then((m) => m.loadCheckCreate()));

/** HA 상태 검사: 목록과 만들기·바꾸기·지우기. 누구나 읽고 admin만 바꾼다. */
export function HaChecksPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const checks = useQuery({
    queryKey: CHECKS_KEY,
    queryFn: () => call(api.GET("/ha-checks")),
    select: (list) => list.items,
  });
  const nodes = useList("node");
  const pools = useList("storage-pool");
  // 만들기는 `check`가 null(비슷하게·초안은 `start`), 바꾸기는 그 검사
  const [editing, setEditing] = useState<{ check: HaCheck | null; start?: CreateParams }>();
  const [deleting, setDeleting] = useState<HaCheck | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useOpener();
  const state = useTableState("ha-checks");
  const write = perms.can("write", "ha-check");
  const list = [...(checks.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  const reload = () => queryClient.invalidateQueries({ queryKey: CHECKS_KEY });
  const navigate = useNavigate();
  useCreateParam(
    (start) => setEditing({ check: null, start }),
    write,
    nodes.isSuccess && pools.isSuccess && checks.isSuccess,
  );
  // 다중 조건 검사(계획 82-7): 모든 노드가 `rule-builder`를 알 때만 편집기로 만든다(아니면 빠른 대화상자만).
  const builder = useRuleBuilderMissing();
  const multi = list.some(isWhenCheck);
  // 관찰 모드 검사의 "했을 일"(지난 7일 기록 Task 수) — 다중 조건 검사가 있을 때만 묻는다.
  const observed = useQuery({
    queryKey: [...CHECKS_KEY, "observed"],
    queryFn: () => call(api.GET("/ha-checks/-observed")),
    select: (r) => new Map(r.checks.map((c) => [c.check, c])),
    enabled: multi,
  });
  const watching = list.filter((c) => c.spec.observe === true);
  const [ending, setEnding] = useState<HaCheck | null>(null);
  const [endOpen, setEndOpen] = useState(false);
  // 조건 문장(HA 잎의 말)은 빌더 문구에 있다 — 다중 조건 검사가 있으면 받는다.
  const [, setStrings] = useState(false);
  useEffect(() => {
    if (multi) {
      void loadRuleStrings().then(() => setStrings(true));
    }
  }, [multi]);
  const did = (name: string) => observed.data?.get(name)?.count ?? 0;

  const columns: Column<HaCheck>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (check) => check.name,
      className: "font-medium",
      cell: (check) => (
        <>
          {check.name}
          {check.spec.observe && (
            <Badge variant="secondary" className="ml-2">
              {t("haChecks.observeBadge")}
            </Badge>
          )}
        </>
      ),
    },
    {
      id: "role",
      header: t("haChecks.role"),
      value: (check) => check.spec.role,
      cell: (check) => t(`haChecks.roles.${check.spec.role}`),
    },
    {
      id: "target",
      header: t("haChecks.target"),
      className: "max-w-96 text-xs",
      cell: (check) =>
        check.spec.when ? (
          <span className="break-keep whitespace-normal">{conditionLine(check.spec.when, t)}</span>
        ) : (
          <span className="font-mono">
            {check.spec.target ? targetText(check.spec.target) : "—"}
          </span>
        ),
    },
    {
      id: "onFail",
      header: t("haChecks.onFail"),
      cell: (check) =>
        check.spec.on_fail ? (
          t(`haChecks.actions.${check.spec.on_fail}`)
        ) : (
          <>
            {t(`haChecks.actions.${defaultAction(check.spec.role)}`)}
            <span className="ml-1 text-xs text-muted-foreground">{t("haChecks.roleDefault")}</span>
          </>
        ),
    },
    {
      id: "grace",
      header: t("haChecks.grace"),
      priority: 2,
      value: (check) => check.spec.grace_secs ?? DEFAULT_GRACE_SECS,
      cell: (check) => t("haChecks.seconds", { n: check.spec.grace_secs ?? DEFAULT_GRACE_SECS }),
    },
    {
      id: "overrides",
      header: t("haChecks.overrides"),
      priority: 3,
      className: "font-mono text-xs",
      cell: (check) =>
        Object.entries(check.spec.nodes ?? {})
          .sort(([a], [b]) => a.localeCompare(b))
          .map(([node, target]) => `${node}=${targetText(target)}`)
          .join(", ") || "—",
    },
    {
      id: "wouldHave",
      header: t("haChecks.wouldHave"),
      priority: 2,
      className: "tabular-nums",
      cell: (check) => (check.spec.when && did(check.name) > 0 ? did(check.name) : "-"),
    },
    {
      id: "state",
      header: t("common.state"),
      // 서버는 켜짐(기본)을 쓰지 않는다.
      value: (check) => ((check.spec.enabled ?? true) ? 1 : 0),
      cell: (check) => (
        <StatusChip tone={(check.spec.enabled ?? true) ? "success" : "neutral"}>
          {t((check.spec.enabled ?? true) ? "haChecks.enabled" : "haChecks.disabled")}
        </StatusChip>
      ),
    },
    ...(write
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (check: HaCheck) => (
              <RowActions
                name={check.name}
                primary={{
                  id: "edit",
                  label: t("table.edit"),
                  reason: !nodes.isSuccess || !pools.isSuccess ? t("common.loading") : null,
                  onSelect: (el) => {
                    // 다중 조건 검사는 편집기 쪽에서 고친다.
                    if (isWhenCheck(check)) {
                      void navigate(`/ha-checks/${encodeURIComponent(check.name)}`);
                      return;
                    }
                    opener.from(el, () => setEditing({ check }));
                  },
                }}
                similar={
                  isWhenCheck(check)
                    ? null
                    : (el) =>
                        opener.from(el, () =>
                          setEditing({ check: null, start: { from: check.id } }),
                        )
                }
                items={[
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: (el) =>
                      opener.from(el, () => {
                        setDeleting(check);
                        setDeleteOpen(true);
                      }),
                  },
                ]}
              />
            ),
          } satisfies Column<HaCheck>,
        ]
      : []),
  ];

  return (
    <div className="flex flex-col gap-4 break-keep">
      <PageHeader
        id="ha-checks-title"
        nav="/ha-checks"
        help="haChecks"
        // 노드가 스스로 하는 클러스터 링크 검사 안내는 소개 단락에(표 아래 틀 없는 문장 대신 — 계획 85-8)
        intro={`${t("help.haChecks.intro")} ${t("haChecks.autoNote")}`}
        actions={
          write && (
            <div className="flex flex-wrap items-center gap-2 text-sm">
              {/* 노드·풀 목록을 읽어야 대상을 고른다. */}
              {!nodes.isSuccess && <ListPending error={nodes.error} />}
              {nodes.isSuccess && !pools.isSuccess && <ListPending error={pools.error} />}
              {builder.ready && (
                <Button asChild variant="outline">
                  <Link to="/ha-checks/-new">
                    <ListTree />
                    {t("haChecks.multiCreate")}
                  </Link>
                </Button>
              )}
              {/* 목록이 비었으면 만들기 단추는 빈 화면 가운데 하나만 둔다 */}
              {!checks.isPending && !(checks.isSuccess && list.length === 0) && (
                <Button
                  disabled={!nodes.isSuccess || !pools.isSuccess || !checks.isSuccess}
                  onClick={(e) => opener.from(e.currentTarget, () => setEditing({ check: null }))}
                >
                  <Plus />
                  {t("haChecks.createTitle")}
                </Button>
              )}
            </div>
          )
        }
      />
      {watching.map((check) => (
        <div
          key={check.id}
          className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-info/40 bg-info-soft px-3 py-2 text-sm"
        >
          <Eye className="size-4 shrink-0 text-info-fg" aria-hidden />
          <span className="min-w-0 break-keep">
            <span className="font-medium">{check.name}</span>
            {" · "}
            {t("haChecks.watching", { count: did(check.name) })}
          </span>
          {write && (
            <Button
              size="sm"
              variant="outline"
              className="ml-auto"
              onClick={(e) =>
                opener.from(e.currentTarget, () => {
                  setEnding(check);
                  setEndOpen(true);
                })
              }
            >
              {t("haChecks.endObserve")}
            </Button>
          )}
        </div>
      ))}
      {checks.isSuccess && list.length === 0 ? (
        <EmptyState
          title={t("haChecks.empty")}
          description={t("help.haChecks.empty")}
          diagram="haFencing"
          help="haChecks.page"
          action={
            write && (
              <Button
                disabled={!nodes.isSuccess || !pools.isSuccess}
                onClick={(e) => opener.from(e.currentTarget, () => setEditing({ check: null }))}
              >
                <Plus />
                {t("haChecks.createTitle")}
              </Button>
            )
          }
        />
      ) : (
        <DataTable
          id="ha-checks"
          labelledBy="ha-checks-title"
          rows={list}
          columns={columns}
          rowId={(check) => check.id}
          rowName={(check) => check.name}
          query={checks}
          state={state}
          search={(check) => check.name}
          pageSize="fit"
          empty={t("haChecks.empty")}
        />
      )}
      {editing && (
        <Suspense fallback={null}>
          <CheckCreate
            check={editing.check}
            checks={checks.data ?? []}
            start={editing.start}
            preview={builder.ready}
            onClose={() => {
              setEditing(undefined);
              opener.back();
            }}
            onSaved={reload}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={endOpen}
        onOpenChange={setEndOpen}
        returnFocus={opener.ref}
        title={t("haChecks.endObserveTitle", { name: ending?.name })}
        description={t("haChecks.endObserveDescription", {
          action: ending
            ? t(`haChecks.actions.${ending.spec.on_fail ?? defaultAction(ending.spec.role)}`)
            : "",
          count: ending ? did(ending.name) : 0,
        })}
        confirmLabel={t("haChecks.endObserve")}
        onConfirm={async () => {
          const check = ending!;
          const spec = { ...check.spec };
          delete spec.observe;
          await call(
            api.PUT("/ha-checks/{key}", {
              params: { path: { key: check.id }, header: { "If-Match": check.revision } },
              body: { labels: check.labels, spec },
            }),
          );
          await reload();
          toast.success(t("haChecks.observeEnded", { name: check.name }));
        }}
      />
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("haChecks.deleteTitle", { name: deleting?.name })}
        description={t("haChecks.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const check = deleting!;
          await call(api.DELETE("/ha-checks/{key}", { params: { path: { key: check.id } } }));
          await reload();
          toast.success(t("haChecks.deleted", { name: check.name }));
        }}
      />
    </div>
  );
}
