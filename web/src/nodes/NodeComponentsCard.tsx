// 노드 개요의 "구성 요소 판" 카드(계획 143-5): 노드가 알린 QEMU·커널·OVS·OVN·swtpm·redb·orbivisord 판. 노드가 판을 알렸을 때만
// 그린다(옛 노드·아직 재지 않은 노드는 없음).
import { useTranslation } from "react-i18next";

import type { Node } from "@/api/types";
import { Section } from "@/components/Section";

/** 보이는 차례와 이름(이름표가 없는 키는 뒤에 키 그대로) */
const ORDER = ["orbivisord", "qemu", "kernel", "ovs", "ovn", "swtpm", "redb"] as const;
const LABEL: Record<string, string> = {
  orbivisord: "orbivisord",
  qemu: "QEMU",
  ovs: "OVS",
  ovn: "OVN",
  swtpm: "swtpm",
  redb: "redb",
};

export function NodeComponentsCard({ node }: { node: Node }) {
  const { t } = useTranslation();
  const components = node.status.components ?? {};
  const keys = Object.keys(components).sort((a, b) => rank(a) - rank(b) || a.localeCompare(b));
  if (keys.length === 0) {
    return null;
  }
  return (
    <Section title={t("nodes.components.title")} card>
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-[13px]">
        {keys.map((key) => (
          <div key={key} className="contents">
            <dt className="whitespace-nowrap text-muted-foreground">
              {key === "kernel" ? t("nodes.components.kernel") : (LABEL[key] ?? key)}
            </dt>
            <dd className="min-w-0 truncate font-mono text-xs leading-5" title={components[key]}>
              {components[key]}
            </dd>
          </div>
        ))}
      </dl>
    </Section>
  );
}

function rank(key: string): number {
  const i = (ORDER as readonly string[]).indexOf(key);
  return i === -1 ? ORDER.length : i;
}
