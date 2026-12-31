import { Suspense } from "react";
import { useTranslation } from "react-i18next";

import type { Folder, FolderKind } from "@/api/types";
import { describeAudit } from "@/audit/describe";
import type { Permissions } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { UsageMeter } from "@/components/UsageMeter";
import { formatDimension, usageBars, useFolderUsage } from "@/folders/UsageBars";
import { useFolderAudit } from "@/inventory/api";
import {
  CLUSTER,
  countOf,
  type FolderCounts,
  type Inventory,
  ITEM_KINDS,
  nodeTarget,
  pathOf,
  rootKind,
} from "@/inventory/model";
import { formatTime } from "@/lib/format";
import { MembersPanel, PermissionsPanel, SharedPanel } from "@/permissions/lazyPanel";

export const SIDE_TABS = ["summary", "permissions", "quota", "history"] as const;
export type SideTab = (typeof SIDE_TABS)[number];

/** 할당량이 있는 폴더 종류(스토리지 폴더는 없다) */
export function hasQuota(kind: FolderKind | undefined): boolean {
  return kind === "vm" || kind === "network" || kind === "workspace";
}

/**
 * 이 노드에서 보이는 옆 칸 탭(설계 §4.4): 할당량은 할당량이 있는 폴더, 기록은 감사 로그를 읽는 admin. 공용의 권한 탭(클러스터
 * 관리자 수 — 계획 102-4)은 클러스터 관리자만.
 */
export function sideTabs(inv: Inventory, id: string, perms: Pick<Permissions, "has">): SideTab[] {
  const folder = inv.byId.get(id);
  return SIDE_TABS.filter(
    (tab) =>
      (tab !== "permissions" || id !== CLUSTER || perms.has("cluster.admin")) &&
      (tab !== "quota" || hasQuota(folder?.spec.kind)) &&
      (tab !== "history" || (folder !== undefined && perms.has("cluster.admin"))),
  );
}

/**
 * 옆 칸(설계 §4.4): 요약 · 권한 · 할당량 · 기록. 처음 열 때 권한을 줄 수 있으면 권한, 아니면 요약.
 */
export function SidePanel({
  inv,
  id,
  counts,
  tab,
  onTab,
  onEditQuota,
}: {
  inv: Inventory;
  id: string;
  counts: Record<string, FolderCounts> | undefined;
  tab: SideTab | null;
  onTab(tab: SideTab): void;
  onEditQuota(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const tabs = sideTabs(inv, id, perms);
  const target = nodeTarget(id);
  const fallback: SideTab = perms.has("permission.modify", target) ? "permissions" : "summary";
  const current = tab && tabs.includes(tab) ? tab : fallback;
  const folder = inv.byId.get(id);
  const label =
    id === CLUSTER
      ? t("folders.root")
      : folder
        ? pathOf(inv, id)
        : t(`inventory.section.${rootKind(id)}`);
  // 권한 탭의 모습(계획 102-4): 공용은 클러스터 관리자, 공간은 구성원(바꿀 수 있을 때 — 아니면 내 권한), 그 밖은 grant
  const accessTab =
    id === CLUSTER
      ? "admins"
      : folder?.spec.kind === "workspace" && perms.has("permission.modify", target)
        ? "members"
        : "permissions";

  return (
    <Tabs value={current} onValueChange={(v) => onTab(v as SideTab)} className="min-w-0 gap-3">
      <TabsList variant="line" aria-label={t("inventory.sideTabs")}>
        {tabs.map((x) => (
          <TabsTrigger key={x} value={x}>
            {t(`inventory.tab.${x === "permissions" ? accessTab : x}`)}
          </TabsTrigger>
        ))}
      </TabsList>
      <TabsContent value="summary">
        {current === "summary" && <SummaryTab inv={inv} id={id} counts={counts} />}
      </TabsContent>
      <TabsContent value="permissions">
        {current === "permissions" && (
          <Suspense fallback={null}>
            {accessTab === "admins" ? (
              <SharedPanel />
            ) : accessTab === "members" ? (
              <MembersPanel folder={id} label={label} />
            ) : (
              <PermissionsPanel target={target} label={label} />
            )}
          </Suspense>
        )}
      </TabsContent>
      <TabsContent value="quota">
        {current === "quota" && folder && <QuotaTab folder={folder} onEdit={onEditQuota} />}
      </TabsContent>
      <TabsContent value="history">
        {current === "history" && folder && <HistoryTab folder={folder} />}
      </TabsContent>
    </Tabs>
  );
}

function SummaryTab({
  inv,
  id,
  counts,
}: {
  inv: Inventory;
  id: string;
  counts: Record<string, FolderCounts> | undefined;
}) {
  const { t } = useTranslation();
  const folder = inv.byId.get(id);
  const c = counts?.[id];
  const rows: [string, React.ReactNode][] = [
    ...(folder
      ? ([
          [t("inventory.pathLabel"), pathOf(inv, id)],
          [t("inventory.kind"), t(`inventory.folderKind.${folder.spec.kind}`)],
          ...(folder.spec.trusted_hosts
            ? [[t("inventory.trustedHosts"), t("inventory.trustRequired")]]
            : []),
        ] as [string, React.ReactNode][])
      : []),
    ...ITEM_KINDS.map(
      (k) => [t(`inventory.itemKind.${k}`), countOf(c?.subtree, [k])] as [string, number],
    ).filter(([, n]) => n > 0),
    [t("inventory.subfolders"), c?.subtree.folder ?? 0],
  ];
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm">
      {rows.map(([k, v]) => (
        <div key={k} className="contents">
          <dt className="text-muted-foreground">{k}</dt>
          <dd className="min-w-0 truncate text-right tabular-nums">{v}</dd>
        </div>
      ))}
    </dl>
  );
}

/** 할당량 탭: 차원마다 사용/상한 막대(묶는 조상이 있으면 그 경로), 바꾸기는 부모의 `inventory.quota` */
function QuotaTab({ folder, onEdit }: { folder: Folder; onEdit(): void }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const usage = useFolderUsage(folder.id);
  const parent = folder.spec.parent ? nodeTarget(folder.spec.parent) : nodeTarget(CLUSTER);
  const canEdit = perms.has("inventory.quota", parent);
  return (
    <section className="flex flex-col gap-3" aria-label={t("inventory.tab.quota")}>
      <div className="flex items-center justify-between gap-2">
        <p className="text-sm text-muted-foreground">
          {folder.spec.quota ? t("inventory.quotaOwn") : t("folders.noQuota")}
        </p>
        {canEdit && (
          <Button size="sm" variant="outline" onClick={onEdit}>
            {t("inventory.change")}
          </Button>
        )}
      </div>
      {usage.data && (
        <ul className="flex flex-col gap-3">
          {usageBars(usage.data, folder.spec.kind).map((bar) => {
            const label = t(`folders.dim.${bar.dim}`);
            return (
              <li key={bar.dim} className="flex flex-col gap-1">
                {bar.limit !== undefined ? (
                  <UsageMeter
                    label={label}
                    size="sm"
                    rows={[
                      {
                        name: t("meter.used"),
                        value: bar.used,
                        total: bar.limit,
                        text: t("folders.usedOf", {
                          used: formatDimension(bar.dim, bar.used),
                          limit: formatDimension(bar.dim, bar.limit),
                        }),
                        overText: t("folders.over"),
                      },
                    ]}
                  />
                ) : (
                  <span className="flex justify-between gap-2 text-sm">
                    <span>{label}</span>
                    <span className="text-muted-foreground tabular-nums">
                      {formatDimension(bar.dim, bar.used)} · {t("folders.noLimit")}
                    </span>
                  </span>
                )}
                {bar.boundBy && (
                  <span className="text-xs text-muted-foreground">
                    {t("folders.boundBy", { path: bar.boundBy })}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}
      <p className="text-xs text-muted-foreground">{t("folders.quotaHint")}</p>
    </section>
  );
}

/** 기록 탭(admin): 이 폴더와 하위에 관한 감사 줄 30일 */
function HistoryTab({ folder }: { folder: Folder }) {
  const { t, i18n } = useTranslation();
  const audit = useFolderAudit(folder.id, true);
  const entries = audit.data?.entries ?? [];
  if (!audit.data) {
    return (
      <p className="text-sm text-muted-foreground">
        {audit.isError ? t("inventory.historyFailed") : t("common.loading")}
      </p>
    );
  }
  if (entries.length === 0) {
    return <p className="text-sm text-muted-foreground">{t("inventory.historyEmpty")}</p>;
  }
  return (
    <ol className="flex flex-col gap-2 text-sm" aria-label={t("inventory.tab.history")}>
      {entries.map((e) => {
        const time = new Date(e.time);
        return (
          <li key={e.id} className="flex flex-col gap-0.5 border-b pb-2 last:border-b-0">
            <span className="break-words">
              {e.detail ?? describeAudit(e, t) ?? e.action}
              {e.status >= 400 && <span className="ml-1 text-danger-fg">({e.status})</span>}
            </span>
            <span className="text-xs text-muted-foreground">
              <time dateTime={time.toISOString()}>{formatTime(time, i18n.language)}</time>
              {e.user && ` · ${e.user}`}
            </span>
          </li>
        );
      })}
    </ol>
  );
}
