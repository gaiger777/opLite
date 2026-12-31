// 네트워크 쉽게 보기(사용자 요청: VM 만들기의 NIC에서 보이는 VXLAN·VLAN·flat·DHCP 같은 말을 그림과 함께 쉽게): 넓은 대화상자.
// 왼쪽은 용어 목록(세로 탭 — 위·아래 화살표로 옮김), 오른쪽은 그 용어의 그림·설명·"언제 고르나요". `NetworkGuideButton`이
// 늦게 받는다(그림과 문구가 VM 만들기 묶음에 들지 않게).
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";

import { focusBack } from "@/components/focusBack";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Zoomable } from "@/components/Zoomable";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { GuideDiagram } from "@/networks/guide/diagrams";
import { GUIDE_TOPICS, type GuideTopic } from "@/networks/guide/topics";

function TopicBody({ topic }: { topic: GuideTopic }) {
  const { t } = useTranslation();
  const key = `netGuide.topic.${topic}`;
  const body = t(`${key}.body`, { returnObjects: true }) as string[];
  const points = t(`${key}.points`, { returnObjects: true }) as string[];
  return (
    <div className="flex flex-col gap-3">
      <h3 className="text-base font-semibold">{t(`${key}.name`)}</h3>
      <div className="rounded-lg border bg-card p-3">
        <Zoomable
          title={t(`${key}.name`)}
          description={t(`${key}.alt`)}
          className="max-w-[560px]"
          large={<GuideDiagram topic={topic} />}
        >
          <GuideDiagram topic={topic} />
        </Zoomable>
      </div>
      {body.map((p) => (
        <p key={p} className="leading-relaxed">
          {p}
        </p>
      ))}
      <h4 className="mt-1 font-semibold">{t(`${key}.pointsTitle`)}</h4>
      <ul className="flex list-disc flex-col gap-1 pl-5">
        {points.map((p) => (
          <li key={p}>{p}</li>
        ))}
      </ul>
    </div>
  );
}

/** 주제 `topic`에서 여는 네트워크 쉽게 보기 창. 닫으면 초점을 `returnFocus`(연 단추)로 돌린다. */
export function NetworkGuide({
  open,
  topic,
  onClose,
  returnFocus,
}: {
  open: boolean;
  topic: GuideTopic;
  onClose(): void;
  returnFocus: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const [current, setCurrent] = useState<GuideTopic>(topic);
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent size="xl" onCloseAutoFocus={(e) => focusBack(e, returnFocus)}>
        <DialogHeader>
          <DialogTitle>{t("netGuide.title")}</DialogTitle>
          <DialogDescription>{t("netGuide.description")}</DialogDescription>
        </DialogHeader>
        <Tabs
          orientation="vertical"
          value={current}
          onValueChange={(v) => setCurrent(v as GuideTopic)}
          className="flex-col gap-4 sm:flex-row"
        >
          <TabsList
            variant="line"
            aria-label={t("netGuide.topics")}
            className="shrink-0 items-stretch sm:w-48"
          >
            {GUIDE_TOPICS.map((id) => (
              <TabsTrigger key={id} value={id} className="whitespace-normal text-left">
                {t(`netGuide.topic.${id}.name`)}
              </TabsTrigger>
            ))}
          </TabsList>
          {GUIDE_TOPICS.map((id) => (
            <TabsContent key={id} value={id} className="min-w-0 flex-1">
              <TopicBody topic={id} />
            </TabsContent>
          ))}
        </Tabs>
      </DialogContent>
    </Dialog>
  );
}
