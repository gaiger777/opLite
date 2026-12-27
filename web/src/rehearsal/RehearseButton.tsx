import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { FLOW_OBSERVE, useClusterFeature } from "@/flows/feature";
import { errorMessage } from "@/i18n/errors";
import { type Change, type Rehearsal, rehearse } from "@/rehearsal/api";
import { RehearsalResult } from "@/rehearsal/RehearsalResult";

export interface RehearseProps {
  /** 저장할 바뀜. 입력이 틀려 아직 보낼 수 없으면 null */
  changes: Change[] | null;
  /** 노드를 끄는 미리 보기면 그 말로 */
  nodeOff?: boolean;
}

type Answer = { of: string; result: Rehearsal } | { of: string; error: string };

/** 저장하기 전에 무엇이 끊기는지 보는 단추. 결과는 아래에 펴고, 입력이 바뀌면 앞 결과를 감춘다. */
export function RehearseButton({ changes, nodeOff = false }: RehearseProps) {
  const { t } = useTranslation();
  const feature = useClusterFeature(FLOW_OBSERVE);
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [running, setRunning] = useState(false);
  const of = JSON.stringify(changes);
  const shown = answer?.of === of ? answer : null;

  if (feature === "no") {
    return null;
  }

  async function run() {
    if (!changes) {
      return;
    }
    setRunning(true);
    try {
      setAnswer({ of, result: await rehearse(changes) });
    } catch (err) {
      setAnswer({ of, error: errorMessage(t, err) });
    } finally {
      setRunning(false);
    }
  }

  return (
    <div className="flex min-w-0 flex-col gap-2">
      <Button
        type="button"
        variant="outline"
        size="sm"
        className="w-fit"
        disabled={!changes || running}
        onClick={() => void run()}
      >
        {t(nodeOff ? "rehearsal.nodeOff" : "rehearsal.button")}
      </Button>
      {running && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("rehearsal.running")}
        </p>
      )}
      {!running && shown && "error" in shown && (
        <p role="alert" className="text-sm text-destructive">
          {shown.error}
        </p>
      )}
      {!running && shown && "result" in shown && <RehearsalResult result={shown.result} />}
    </div>
  );
}
