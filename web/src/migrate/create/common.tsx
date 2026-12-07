// 새 이전 작성기(만들기 개편 CX-10 — 설계 §10 줄 2·3, §11 "새 이전")의 공통 조각: 원본마다 작성기 하나(디스크·OVA·ESXi·
// 다른 Orbivisor·VMware)를 그리고, 모든 작성기의 첫 패널은 같은 [원본] 카드다. 원본을 바꾸면 화면이 그 원본의 작성기로 바꾸며
// 원본마다 고친 값은 화면이 메모리에 쥐고 있다(ESXi 비밀번호도 메모리에만 — 탭 초안에는 비밀을 쓰지 않는다).
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

import type { Permissions } from "@/auth/permissions";
import { ChoiceCards } from "@/composer/Choices";
import type { PanelSpec } from "@/composer/types";
import {
  type MigrateSource,
  missingPrivilege,
  type SourceId,
  SOURCE_GROUPS,
  SOURCES,
} from "@/migrate/sources";

/** 화면이 원본 작성기에 건네는 것 */
export interface FlowHost {
  /** 그 원본에서 고치던 값(원본을 바꿨다 돌아오면·새로 고침) — 없으면 기본값 */
  kept: unknown;
  /** 처음 연 채로 둘 패널(`?panel=` — 옛 `?step=`도) */
  panel?: string;
  /** 값이 바뀜(화면이 쥐고 탭 초안에 남긴다) */
  onChange(v: unknown): void;
  /** 원본 카드에서 다른 원본을 고름 */
  onSource(id: SourceId): void;
  /** 만들었음(남긴 초안을 지운다) */
  onDone(): void;
}

/** 원본 카드를 고를 수 없는 까닭(준비 중·권한) */
export function sourceReason(
  t: TFunction,
  s: MigrateSource,
  perms: Pick<Permissions, "has" | "reads">,
): string | undefined {
  if (s.soon) {
    return t("migrations.soon", { name: t(`migrations.source.${s.id}.name`) });
  }
  const missing = missingPrivilege(s, perms);
  return missing ? t("migrations.noPermission", { what: missing }) : undefined;
}

function SourcePicker({
  current,
  perms,
  onSource,
  close,
}: {
  current: SourceId;
  perms: Pick<Permissions, "has" | "reads">;
  onSource(id: SourceId): void;
  close(): void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3">
      {SOURCE_GROUPS.map((group) => (
        <section key={group} className="flex flex-col gap-1.5">
          <h3 className="text-[12.5px] font-medium text-muted-foreground">
            {t(`migrations.group.${group}`)}
          </h3>
          <ChoiceCards
            label={t(`migrations.group.${group}`)}
            focus={SOURCES.some((s) => s.group === group && s.id === current)}
            choices={SOURCES.filter((s) => s.group === group).map((s) => {
              const Icon = s.icon;
              return {
                id: s.id,
                label: t(`migrations.source.${s.id}.name`),
                description: t(`migrations.source.${s.id}.description`),
                when: s.badges.map((b) => t(`migrations.badge.${b.key}`)).join(" · "),
                icon: <Icon aria-hidden className="size-4 shrink-0" />,
                current: s.id === current,
                reason: sourceReason(t, s, perms),
                onChoose: () => {
                  close();
                  if (s.id !== current) {
                    onSource(s.id);
                  }
                },
              };
            })}
          />
        </section>
      ))}
    </div>
  );
}

/** [원본] 패널(모든 원본 작성기의 첫 줄): 카드를 고르면 화면이 그 원본의 작성기로 바꾼다. */
export function sourcePanel<V, W>(
  t: TFunction,
  source: MigrateSource,
  host: Pick<FlowHost, "onSource">,
  perms: Pick<Permissions, "has" | "reads">,
  cols = 2,
): PanelSpec<V, W> {
  return {
    id: "source",
    title: t("migrations.step.source"),
    at: { col: 1, row: 1, span: cols },
    wide: true,
    summary: () =>
      `${t(`migrations.source.${source.id}.name`)} — ${t(`migrations.source.${source.id}.sub`)}`,
    filled: () => true,
    picker: (p) => (
      <SourcePicker current={source.id} perms={perms} onSource={host.onSource} close={p.close} />
    ),
  };
}

/** 작은 폼 칸 격자(위끝 맞춤) */
export const FIELDS = "grid items-start gap-3 sm:grid-cols-2";
