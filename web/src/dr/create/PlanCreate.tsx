// 새 복구 계획 작성기(만들기 개편 CX-11)의 그릇: 세상(원격·풀·네트워크·보안 그룹·폴더·계획·노드)을 읽어 작성기 화면에 넘긴다.
// 처음 값은 넘겨받은 초안(`?draft=`) → 비슷하게(`?from=`) → 이 탭에 남은 초안(새로 고침·뒤로 가기 — 설계 §4.7) → 똑똑한 기본값.
import { useQueryClient } from "@tanstack/react-query";
import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { Composer } from "@/composer/Composer";
import { takeDraft } from "@/composer/draft";
import type { CreateCtx } from "@/composer/types";
import { oldNodes, refreshDr, usePlans } from "@/dr/api";
import { forgetPageDraft, PAGE_DRAFT } from "@/dr/edits";
import {
  initialPlan,
  planFrom,
  planSpecOf,
  type PlanValues,
  type PlanWorld,
} from "@/dr/create/plan";
import { emptyDraft, newGroup } from "@/dr/model";
import { folderPath, folderTree } from "@/folders/folders";
import { settled } from "@/networks/create/common";
import { useRemotes } from "@/remotes/remotes";
import { useRouted } from "@/routing/routing";

/** 이 탭에 남기는 초안의 자리(만들면·버리면 지움) */
export function readPageDraft(): PlanValues | null {
  try {
    const raw = sessionStorage.getItem(PAGE_DRAFT);
    if (!raw) {
      return null;
    }
    const v = JSON.parse(raw) as PlanValues;
    // 그룹의 React key는 이 화면에서 새로(모듈 수가 처음부터 다시 센다). 옛 화면이 남긴 초안에는 복제 칸이 없다.
    return {
      ...v,
      replication: v.replication ?? emptyDraft().replication,
      overwrite: v.overwrite ?? [],
      groups: v.groups.map((g) => ({ ...g, key: newGroup(g.name).key })),
    };
  } catch {
    return null;
  }
}

export function PlanCreate({
  from,
  draft,
  panel,
  onChange,
}: {
  from?: string;
  draft?: string;
  panel?: string;
  /** 값이 바뀜(`dirty` — 처음 값과 다르거나 남은 초안을 이었음) */
  onChange(v: PlanValues, dirty: boolean): void;
}) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const perms = usePermissions();
  const remotes = useRemotes();
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const networks = useList("network");
  const groups = useList("security-group");
  const folders = useList("folder");
  const vms = useList("vm");
  const plans = usePlans();
  const routed = useRouted();
  const ready =
    settled(remotes) &&
    settled(pools) &&
    settled(nodes) &&
    settled(networks) &&
    settled(vms) &&
    settled(plans) &&
    settled(folders);
  const tree = folderTree(folders.data, "vm");
  const world: PlanWorld = {
    remotes: remotes.data ?? [],
    pools: pools.data ?? [],
    nodes: nodes.data ?? [],
    networks: networks.data ?? [],
    securityGroups: (groups.data ?? []).map((g) => g.name).sort(),
    routed: new Set((routed.data ?? []).map((r) => r.network)),
    folders: tree.folders.map((f) => folderPath(tree, f.id)).sort(),
    plans: plans.data ?? [],
    old: oldNodes(nodes.data),
    vms: vms.data ?? [],
  };
  const ctx = { world, perms, folder: "", ready };
  // 이 탭에 남은 초안(넘겨받은 초안·비슷하게가 없을 때만 — 이으면 고친 것으로 본다: 떠날 때 묻고 버리면 지움)
  const [kept] = useState(() => (draft || from ? null : readPageDraft()));
  const start = useMemo(
    () =>
      (c: CreateCtx<PlanWorld>): PlanValues => {
        if (kept) {
          return kept;
        }
        const drafted = draft ? takeDraft<Partial<PlanValues>>("dr-plan", draft) : null;
        const source = from
          ? c.world.plans.find((p) => p.id === from || p.name === from)
          : undefined;
        const v = source ? planFrom(source, c.world) : initialPlan(c.world);
        return drafted ? { ...v, ...drafted } : v;
      },
    // 처음 한 번(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );
  const spec = useMemo(
    () =>
      planSpecOf(t, start, async () => {
        forgetPageDraft();
        await refreshDr(queryClient);
      }),
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language],
  );
  // 처음 값(고치지 않은 초안은 남기지 않는다)
  const first = useRef<string | null>(null);
  if (!ready) {
    return null;
  }
  return (
    <Composer
      spec={spec}
      ctx={ctx}
      listHref="/dr-plans"
      panel={panel}
      onChange={(v) => {
        const text = JSON.stringify(v);
        first.current ??= text;
        const dirty = kept !== null || text !== first.current;
        try {
          if (dirty) {
            sessionStorage.setItem(PAGE_DRAFT, text);
          } else {
            sessionStorage.removeItem(PAGE_DRAFT);
          }
        } catch {
          // 저장소 없음·꽉 참: 남기지 않는다
        }
        onChange(v, dirty);
      }}
    />
  );
}
