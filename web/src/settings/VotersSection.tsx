import { useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useCluster, useList, useSettings } from "@/api/live";
import type { components } from "@/api/schema";
import { usePermissions } from "@/auth/usePermissions";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

type Member = components["schemas"]["MemberView"];

/** 서버가 받는 투표 멤버 상한(홀수)과 기본값 — `VOTER_LIMITS`·`DEFAULT_VOTERS` */
const LIMITS = [3, 5, 7] as const;
const DEFAULT_VOTERS = 5;

/** 지금 멤버 역할별 수 */
export function roleCounts(members: readonly Pick<Member, "role">[]) {
  const count = (role: Member["role"]) => members.filter((m) => m.role === role).length;
  return { voters: count("voter"), learners: count("learner"), observers: count("observer") };
}

/**
 * 클러스터 정족수 카드(계획 47 투표 멤버 상한): 3·5·7 가운데 고르고, 옆에 지금 투표 멤버·learner·관찰 노드 수와 투표
 * 멤버(zone)를 보인다. 노드가 상한보다 적으면 실제 투표 멤버는 그보다 적다고 알린다. 리더의 `VoterKeeper`가 맞춘다.
 */
export function VotersSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const perms = usePermissions();
  const cluster = useCluster(perms.has("cluster.read"));
  const nodes = useList("node");
  const busy = useSettingsBusy();
  const [chosen, setChosen] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const current = settings.data?.spec.voters ?? DEFAULT_VOTERS;
  const voters = chosen ?? current;
  const name = t("settingsUi.voters.name");
  const title = t("settingsUi.voters.title");

  useSaveUnit({
    id: "quorum",
    order,
    title,
    changes: voters !== current ? [name] : [],
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, { voters });
        setChosen(null);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setChosen(null);
      setError(null);
    },
  });

  if (!settings.data) {
    return null;
  }
  const members = cluster.data?.members;
  const zoneOf = (id: string) => nodes.data?.find((n) => n.id === id)?.labels?.zone;
  return (
    <SettingsCard
      id="quorum"
      title={title}
      sub={t("settingsUi.allNodes")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="voters"
        name={name}
        description={t("settingsUi.voters.short")}
        value={t("settingsUi.voters.value", { count: voters })}
        badge={voters === DEFAULT_VOTERS ? "default" : undefined}
      >
        {/* 분할 단추(3·5·7): 라디오라 화살표 키로 옮겨 다닌다. 첫 화면 조각을 흔들지 않게 ToggleGroup 대신 쓴다. */}
        <div
          role="radiogroup"
          aria-labelledby="setting-voters-name"
          aria-describedby="settings-voters-hint"
          className="flex w-fit gap-0.5 rounded-lg bg-muted p-0.5"
        >
          {LIMITS.map((n) => (
            <label
              key={n}
              className={cn(
                "inline-flex h-8 w-12 cursor-pointer items-center justify-center rounded-md border border-transparent px-3 text-sm font-medium tabular-nums has-focus-visible:outline-2 has-focus-visible:outline-ring",
                // 고른 것: 선택 카드(`ChoiceCards`)와 같은 테두리
                "has-checked:border-brand has-checked:ring-3 has-checked:ring-brand/20",
                (!write || busy) && "cursor-not-allowed opacity-60",
              )}
            >
              <input
                type="radio"
                name="settings-voters"
                value={n}
                checked={voters === n}
                disabled={!write || busy}
                onChange={() => setChosen(n === current ? null : n)}
                className="sr-only"
              />
              {n}
            </label>
          ))}
        </div>
        <div
          id="settings-voters-hint"
          className="flex flex-col gap-1 text-xs text-muted-foreground"
        >
          <p className="font-medium text-foreground">
            {t("settingsUi.voters.tolerates", { voters, failures: (voters - 1) / 2 })}
          </p>
          <p>{t("settingsUi.voters.tradeoff")}</p>
          <p>{t("settingsUi.voters.gradual")}</p>
        </div>
        {members && (
          <LiveMembers
            members={members}
            leader={cluster.data?.leader}
            zoneOf={zoneOf}
            voters={voters}
          />
        )}
      </SettingRow>
    </SettingsCard>
  );
}

/** 지금 멤버십(읽기 전용): 역할별 수, 투표 멤버 목록(zone), 노드가 상한보다 적으면 경고 */
function LiveMembers({
  members,
  leader,
  zoneOf,
  voters,
}: {
  members: readonly Member[];
  leader: string | null | undefined;
  zoneOf(id: string): string | undefined;
  voters: number;
}) {
  const { t } = useTranslation();
  const counts = roleCounts(members);
  const list = members
    .filter((m) => m.voter)
    .sort((a, b) => (a.name ?? a.id).localeCompare(b.name ?? b.id));
  return (
    <div
      data-voters-live
      role="group"
      aria-label={t("settingsUi.voters.live")}
      className="flex flex-col gap-2 rounded-lg bg-muted/50 px-3 py-2.5 text-[12.5px]"
    >
      <p className="font-medium">{t("settingsUi.voters.counts", counts)}</p>
      <ul className="flex flex-wrap gap-1.5">
        {list.map((m) => {
          const zone = zoneOf(m.id);
          return (
            <li
              key={m.id}
              className="inline-flex items-center gap-1 rounded-md bg-card px-2 py-0.5 ring-1 ring-border"
            >
              <span>{m.name || m.id.slice(-8)}</span>
              {zone && <span className="text-muted-foreground">· {zone}</span>}
              {m.id === leader && (
                <span className="text-muted-foreground">· {t("settingsUi.voters.leader")}</span>
              )}
              {m.witness && (
                <span className="text-muted-foreground">· {t("settingsUi.voters.witness")}</span>
              )}
            </li>
          );
        })}
      </ul>
      {members.length < voters && (
        <p data-voters-warning className="flex items-start gap-1 text-warning-fg">
          <TriangleAlert aria-hidden className="mt-0.5 size-3.5 shrink-0" />
          {t("settingsUi.voters.fewer", { count: members.length, limit: voters })}
        </p>
      )}
    </div>
  );
}
