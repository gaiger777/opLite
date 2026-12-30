import { useQueryClient } from "@tanstack/react-query";
import { BellOff, Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { ALERTS_KEY } from "@/alerts/alerts";
import { SilenceDialog } from "@/alerts/SilenceDialog";
import {
  type AlertSilence,
  matcherParts,
  SILENCES_KEY,
  type SilenceDraft,
  silenceState,
  useAlertSilences,
} from "@/alerts/silences";
import { call, useApi } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import { stateHint } from "@/stateHints/stateHint";

const TONE = { active: "warning", pending: "info", ended: "neutral" } as const;

/** 빈 무음(모든 경보 — "새 무음") */
const EMPTY: SilenceDraft = { name: "", hours: 1, comment: "" };

/**
 * 경보 › 무음(계획 111-2): 켜짐·예정·끝남(끝난 것은 7일 남는다). `alert.manage`면 새 무음과 끝내기 — 켜진 무음은 지금 끝나고
 * 아직 시작하지 않은 무음은 지워진다. 끝낸 뒤 아직 울리는 경보는 곧바로 알린다.
 */
export function SilencesTab({
  header,
}: {
  /** 화면 머리(새 무음 단추를 오른쪽에 둔다) */
  header(actions: React.ReactNode): React.ReactNode;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const perms = usePermissions();
  const manage = perms.has("alert.manage");
  const silences = useAlertSilences();
  const [creating, setCreating] = useState(false);
  const [ending, setEnding] = useState<string | null>(null);
  const newButton = manage && (
    <Button onClick={() => setCreating(true)}>
      <Plus />
      {t("alerts.silences.new")}
    </Button>
  );
  if (!silences.data) {
    return (
      <>
        {header(newButton)}
        <ListPending error={silences.error} />
        {creating && <SilenceDialog draft={EMPTY} onClose={() => setCreating(false)} />}
      </>
    );
  }
  // 읽은 때로 켜짐·예정·끝남을 가른다(30초마다 다시 읽음)
  const now = silences.dataUpdatedAt;

  async function end(s: AlertSilence) {
    setEnding(s.id);
    try {
      await call(api.DELETE("/alert-silences/{key}", { params: { path: { key: s.id } } }));
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: SILENCES_KEY }),
        queryClient.invalidateQueries({ queryKey: ALERTS_KEY }),
      ]);
      toast.success(t("alerts.silences.ended", { name: s.name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    } finally {
      setEnding(null);
    }
  }

  return (
    <>
      {header(newButton)}
      {silences.data.length === 0 ? (
        <EmptyState
          icon={BellOff}
          title={t("alerts.silences.none")}
          description={t("alerts.silences.noneHelp")}
        />
      ) : (
        <ul aria-label={t("alerts.tab.silences")} className="flex flex-col divide-y text-sm">
          {silences.data.map((s) => {
            const state = silenceState(s.spec, now);
            const parts = matcherParts(s.spec);
            return (
              <li
                key={s.id}
                id={`silence-${s.name}`}
                className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2"
              >
                <StatusChip
                  tone={TONE[state]}
                  hint={
                    state === "pending"
                      ? stateHint("alerts.silencePending")
                      : state === "ended" && stateHint("alerts.silenceEnded")
                  }
                >
                  {t(`alerts.silences.state.${state}`)}
                </StatusChip>
                <span className="font-medium">{s.name}</span>
                <span className="font-mono text-xs break-all">
                  {parts.length > 0 ? parts.join(" ") : t("alerts.silences.all")}
                </span>
                <span className="text-xs text-muted-foreground tabular-nums">
                  <Stamp time={new Date(s.spec.starts_at)} /> –{" "}
                  <Stamp time={new Date(s.spec.ends_at)} />
                </span>
                {manage && state !== "ended" && (
                  <Button
                    size="sm"
                    variant="outline"
                    className="ml-auto"
                    disabled={ending === s.id}
                    aria-label={t("alerts.silences.endOf", { name: s.name })}
                    onClick={() => void end(s)}
                  >
                    {t("alerts.silences.end")}
                  </Button>
                )}
                <p className="basis-full text-xs break-words text-muted-foreground">
                  {s.status.created_by
                    ? t("alerts.silences.by", { who: s.status.created_by, why: s.spec.comment })
                    : s.spec.comment}
                </p>
              </li>
            );
          })}
        </ul>
      )}
      {creating && <SilenceDialog draft={EMPTY} onClose={() => setCreating(false)} />}
    </>
  );
}
