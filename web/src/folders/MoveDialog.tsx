import { useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, UserMinus } from "lucide-react";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useList } from "@/api/live";
import type { MemberKind } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { moveItems } from "@/folders/folders";
import { DIMENSIONS, type Dimension, formatDimension } from "@/folders/UsageBars";
import { INVENTORY_KEY, type MovePreview, type MoveRef, useMovePreview } from "@/inventory/api";
import {
  buildInventory,
  type Inventory,
  kindRoot,
  moveId,
  nodeAccepts,
  nodeTarget,
  pathOf,
  rootKind,
  TREE_KINDS,
} from "@/inventory/model";
import { refreshLbs } from "@/lb/lb";
import { refreshRouting } from "@/routing/routing";

/** 옮길 자원 하나 */
export interface MoveItem extends MoveRef {
  id: string;
  name: string;
  /** 지금 폴더(없으면 루트) */
  folder: string | null;
}

/**
 * 옮긴 결과를 알린다(계획 61 묶음 알림과 같은 꼴). 실패가 있으면 알림이 남는다.
 */
export function announceMove(
  t: (key: string, values?: Record<string, unknown>) => string,
  path: string,
  results: { ok: boolean; key: string; error?: { message: string } }[],
) {
  const ok = results.filter((r) => r.ok).length;
  const failed = results.filter((r) => !r.ok);
  const message = t("folders.moved", { path, ok, total: results.length, failed: failed.length });
  if (failed.length === 0) {
    toast.success(message);
  } else {
    toast.error(message, {
      description: failed.map((r) => `${r.key}: ${r.error?.message ?? ""}`).join("\n"),
      duration: Infinity,
    });
  }
}

/** 일괄 막대의 "폴더로 옮기기…"(가능 n / 불가 m). 끌어 놓기의 키보드·휴대폰 대안이다. */
export function MoveButton<T>({
  items,
  allowed,
  onClick,
}: {
  items: T[];
  allowed(item: T): boolean;
  onClick(): void;
}) {
  const { t } = useTranslation();
  const able = items.filter(allowed).length;
  return (
    <Button
      size="sm"
      variant="outline"
      disabled={able === 0}
      aria-label={t("folders.moveButton", { able, blocked: items.length - able })}
      onClick={onClick}
    >
      {t("folders.moveTo")}
      <span aria-hidden className="text-xs tabular-nums opacity-70">
        {able}/{items.length}
      </span>
    </Button>
  );
}

/** 노드(폴더·종류 묶음)의 이름: `/team-a/prod`, 묶음은 "VM·템플릿 맨 위" */
export function nodeLabel(t: (key: string) => string, inv: Inventory, id: string) {
  const root = rootKind(id);
  return root ? t(`inventory.topOf.${root}`) : pathOf(inv, id);
}

/** 이 자원들을 옮길 수 있는 곳: 모두를 받는 폴더·묶음 가운데 `inventory.move`가 있는 것(경로순) */
export function moveTargets(
  inv: Inventory,
  kinds: readonly string[],
  has: (id: string) => boolean,
): string[] {
  const roots = TREE_KINDS.map(kindRoot);
  const folders = [...inv.byId.keys()].sort((a, b) => pathOf(inv, a).localeCompare(pathOf(inv, b)));
  return [...roots, ...folders].filter(
    (id) => kinds.every((kind) => nodeAccepts(inv, id, kind)) && has(id),
  );
}

/** 미리 보기의 할당량이 상한을 넘는지 */
export function quotaOver(preview: MovePreview | undefined): boolean {
  return (preview?.quota?.limits ?? []).some((l) =>
    DIMENSIONS.some((d) => {
      const max = l.quota[d];
      return max != null && (l.after[d] ?? 0) > max && (l.after[d] ?? 0) > (l.before[d] ?? 0);
    }),
  );
}

/**
 * 옮기기 미리 보기(설계 §5 흐름 1의 3): 할당량 전·후(넘으면 빨강), 권한을 잃는 주체, 옮길 수 없는 것. 쓰지 않는 서버
 * `dry_run`의 답이다.
 */
export function MovePreviewBox({
  preview,
  items,
  pending,
}: {
  preview: MovePreview | undefined;
  items: readonly MoveItem[];
  pending: boolean;
}) {
  const { t } = useTranslation();
  if (items.length === 0) {
    return null;
  }
  const byKind = new Map<MemberKind, number>();
  for (const item of items) {
    byKind.set(item.kind, (byKind.get(item.kind) ?? 0) + 1);
  }
  const failed = (preview?.items ?? []).filter((r) => !r.ok);
  const limits = preview?.quota?.limits ?? [];
  const lines = limits.flatMap((l) =>
    DIMENSIONS.filter((d) => l.quota[d] != null && (l.after[d] ?? 0) !== (l.before[d] ?? 0)).map(
      (d: Dimension) => {
        const max = l.quota[d]!;
        const after = l.after[d] ?? 0;
        return {
          key: `${l.folder}-${d}`,
          over: after > max,
          text: t("inventory.move.quotaLine", {
            path: l.path,
            dim: t(`folders.dim.${d}`),
            before: formatDimension(d, l.before[d] ?? 0),
            after: formatDimension(d, after),
            limit: formatDimension(d, max),
          }),
        };
      },
    ),
  );
  const losses = preview?.access ?? [];
  return (
    <div
      aria-live="polite"
      aria-busy={pending}
      className="flex flex-col gap-1.5 rounded-[9px] bg-muted px-3 py-2.5 text-sm"
    >
      <p className="font-medium">
        {t("inventory.move.chosen", { count: items.length })}
        {" — "}
        {[...byKind].map(([kind, n]) => t(`inventory.countOf.${kind}`, { count: n })).join(" · ")}
      </p>
      {lines.length === 0 && preview && (
        <p className="text-muted-foreground">{t("inventory.move.noQuota")}</p>
      )}
      {lines.map((line) => (
        <p key={line.key} className={line.over ? "font-medium text-danger-fg" : undefined}>
          {line.over && <AlertTriangle className="mr-1 inline size-3.5 align-[-2px]" aria-hidden />}
          {line.text}
          {line.over && ` ${t("inventory.move.over")}`}
        </p>
      ))}
      {losses.map((loss) => (
        <p key={`${loss.kind}/${loss.key}`} className="text-warning-fg">
          <UserMinus className="mr-1 inline size-3.5 align-[-2px]" aria-hidden />
          {loss.loses.length > 0 &&
            t("inventory.move.loses", {
              item: loss.key,
              who: loss.loses
                .map((p) =>
                  p.type === "group" ? t("inventory.groupNamed", { name: p.name }) : p.name,
                )
                .join(", "),
            })}
          {loss.hidden > 0 && ` ${t("inventory.move.hiddenLoss", { count: loss.hidden })}`}
        </p>
      ))}
      {failed.map((r) => (
        <p key={`${r.kind}/${r.key}`} className="text-danger-fg">
          {r.key}: {r.error?.message ?? t("inventory.move.cannot")}
        </p>
      ))}
    </div>
  );
}

/** 옮긴 뒤 다시 읽기(라우터·유동 IP·부하 분산기는 보기 목록이라 따로) */
export async function afterMove(
  queryClient: ReturnType<typeof useQueryClient>,
  items: readonly MoveRef[],
) {
  if (items.some((i) => i.kind !== "vm" && i.kind !== "storage-pool" && i.kind !== "network")) {
    await Promise.all([refreshRouting(queryClient), refreshLbs(queryClient)]);
  }
  await queryClient.invalidateQueries({ queryKey: [INVENTORY_KEY] });
}

/**
 * 고른 자원을 폴더로 옮기는 확인 창(설계 §5 흐름 2·3): 대상 폴더(트리 순서 경로), 미리 보기(할당량 전·후·권한을 잃는
 * 사람·옮길 수 없는 까닭). 할당량을 넘으면 옮기지 않는다. 끌어 놓기도 이 창을 거친다("다시 묻지 않기" 없음).
 */
export function MoveDialog({
  items,
  initial,
  onClose,
  onDone,
}: {
  items: MoveItem[];
  /** 처음 고른 대상(끌어 놓기) — 트리 노드 id */
  initial?: string;
  onClose(): void;
  /** 옮긴 뒤(고르기 지우기) */
  onDone?(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const folders = useList("folder");
  const inv = useMemo(() => buildInventory(folders.data), [folders.data]);
  const kinds = [...new Set(items.map((i) => i.kind))];
  const targets = moveTargets(inv, kinds, (id) => perms.has("inventory.move", nodeTarget(id)));
  const [dest, setDest] = useState(initial ?? targets[0] ?? "");
  // 이미 그 폴더에 있는 것은 빼고 묻는다.
  const here = (item: MoveItem) =>
    item.folder === dest || (item.folder === null && rootKind(dest) !== null);
  const asked = items.filter((item) => !here(item));
  const preview = useMovePreview(dest ? moveId(dest) : null, asked);
  const failed = new Set(
    (preview.data?.items ?? []).filter((r) => !r.ok).map((r) => `${r.kind}/${r.key}`),
  );
  const able = asked.filter((i) => !failed.has(`${i.kind}/${i.key}`));
  const over = quotaOver(preview.data);

  async function submit() {
    const results = await moveItems(
      moveId(dest) === "root" ? null : dest,
      able.map(({ kind, key }) => ({ kind, key })),
    );
    await afterMove(queryClient, able);
    announceMove(t, nodeLabel(t, inv, dest), results);
    onDone?.();
  }

  return (
    <FormDialog
      title={t("folders.moveTitle", { count: items.length })}
      description={t("inventory.move.description")}
      submitLabel={t("inventory.move.submit", { count: able.length })}
      submitDisabled={!dest || able.length === 0 || over || preview.isFetching}
      className="sm:max-w-lg"
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="move-dest" label={t("folders.destination")} help={t("help.folders.destination")}>
        {(a11y) => (
          <NativeSelect
            id="move-dest"
            className="w-full"
            value={dest}
            onChange={(e) => setDest(e.target.value)}
            {...a11y}
          >
            {targets.length === 0 && <NativeSelectOption value="">—</NativeSelectOption>}
            {targets.map((id) => (
              <NativeSelectOption key={id} value={id}>
                {nodeLabel(t, inv, id)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {asked.length < items.length && (
        <p className="text-sm text-muted-foreground">
          {t("inventory.move.alreadyHere", { count: items.length - asked.length })}
        </p>
      )}
      <MovePreviewBox preview={preview.data} items={asked} pending={preview.isFetching} />
      {over && (
        <p role="alert" className="text-sm text-danger-fg">
          {t("inventory.move.blocked")}
        </p>
      )}
    </FormDialog>
  );
}
