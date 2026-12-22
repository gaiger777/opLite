import { useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useCluster, useList, useSettings } from "@/api/live";
import type { components } from "@/api/schema";
import { usePermissions } from "@/auth/usePermissions";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { FailoverPanel } from "@/settings/FailoverPanel";
import { QuorumPreview } from "@/settings/QuorumPreview";
import { oddVoters } from "@/settings/quorumModel";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

type Member = components["schemas"]["MemberView"];

/** 서버가 받는 투표 멤버 상한(홀수)과 기본값 — `VOTER_LIMITS`·`DEFAULT_VOTERS`(옛 7은 서버가 5로, 옛 1은 3으로, 고를 수 없는 값은 기본 3으로 본다) */
const LIMITS = [3, 5] as const;
const DEFAULT_VOTERS = 3;

/** 지금 멤버 역할별 수 */
export function roleCounts(members: readonly Pick<Member, "role">[]) {
  const count = (role: Member["role"]) => members.filter((m) => m.role === role).length;
  return { voters: count("voter"), learners: count("learner"), observers: count("observer") };
}

/**
 * 클러스터 정족수 카드(계획 47 투표 멤버 상한): 3·5 가운데 고르고(노드 2대 이하는 저절로 1 — 계획 142, 그때도 3대 이상이 될 때의 상한을 고른다), 견디는 장애·과반을 잃으면 생기는 일·역할·권장
 * 구성을 적는다(사용자 2026-12-21 — learner·관찰 노드가 무엇이고 어떻게 정해야 하는지 몰랐다). 옆에 지금 투표 멤버·
 * learner·관찰 노드 수와 투표 멤버(zone). 실제 투표 멤버가 상한보다 적으면(늘 홀수) 알린다. 리더의 `VoterKeeper`가 맞춘다.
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
  const stored = settings.data?.spec.voters ?? DEFAULT_VOTERS;
  const current =
    stored === 1
      ? 3
      : stored === 7
        ? 5
        : (LIMITS as readonly number[]).includes(stored)
          ? stored
          : DEFAULT_VOTERS;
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
  // 노드 2대 이하(위트니스 없이)는 상한과 상관없이 투표 멤버 1 — 고를 것이 없다(계획 142)
  const auto = members !== undefined && members.length <= 2;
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
        value={
          auto
            ? t("settingsUi.voters.valueAuto", { count: voters })
            : t("settingsUi.voters.value", { count: voters })
        }
        badge={voters === DEFAULT_VOTERS ? "default" : "changed"}
      >
        {/* 노드 2대 이하도 3대 이상이 될 때의 상한을 미리 고른다(사용자 2026-12-22). */}
        {auto && (
          <p data-voters-auto className="text-sm">
            {t("settingsUi.voters.auto")}
          </p>
        )}
        {/* 분할 단추(3·5): 라디오라 화살표 키로 옮겨 다닌다. 첫 화면 조각을 흔들지 않게 ToggleGroup 대신 쓴다. */}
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
            {auto
              ? t("settingsUi.voters.autoPair")
              : t("settingsUi.voters.tolerates", { voters, failures: (voters - 1) / 2 })}
          </p>
          <p>{t("settingsUi.voters.quorumLost")}</p>
          <p>{t("settingsUi.voters.tradeoff")}</p>
          <p>{t("settingsUi.voters.gradual")}</p>
        </div>
        <FailoverPanel />
        <Guide />
        {members && (
          <QuorumPreview
            initial={{
              nodes: Math.max(1, members.filter((m) => !m.witness).length),
              limit: voters,
              witness: members.some((m) => m.witness),
              fencing: false,
            }}
          />
        )}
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

/** 역할 넷과 권장 구성(노드 수별) */
function Guide() {
  const { t } = useTranslation();
  const list = (keys: string[]) => (
    <ul className="flex list-disc flex-col gap-0.5 pl-4">
      {keys.map((key) => (
        <li key={key}>{t(`settingsUi.voters.${key}`)}</li>
      ))}
    </ul>
  );
  return (
    <div data-voters-guide className="grid gap-3 text-xs text-muted-foreground md:grid-cols-2">
      <div className="flex flex-col gap-1">
        <p className="font-medium text-foreground">{t("settingsUi.voters.rolesTitle")}</p>
        {list(["roleVoter", "roleLearner", "roleObserver", "roleWitness"])}
      </div>
      <div className="flex flex-col gap-1">
        <p className="font-medium text-foreground">{t("settingsUi.voters.recommendTitle")}</p>
        {list(["recommendSmall", "recommendMid", "recommendLarge"])}
        <p>{t("settingsUi.voters.recommendAuto")}</p>
      </div>
    </div>
  );
}

/** 지금 멤버십(읽기 전용): 역할별 수, 투표 멤버 목록(zone), 실제 투표 멤버가 상한보다 적으면 알림 */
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
      {members.length > 2 && oddVoters(voters, members.length) < voters && (
        <p data-voters-warning className="flex items-start gap-1 text-warning-fg">
          <TriangleAlert aria-hidden className="mt-0.5 size-3.5 shrink-0" />
          {t("settingsUi.voters.fewer", {
            count: members.length,
            actual: oddVoters(voters, members.length),
            limit: voters,
          })}
        </p>
      )}
    </div>
  );
}
