import { useTranslation } from "react-i18next";

import { type LbListener, listenerName, type LbMemberView } from "@/lb/lb";
import { MemberTable } from "@/lb/MemberTable";

/** 리스너의 HTTP 규칙과 규칙마다의 대상(서랍) */
export function RuleList({
  listener,
  members,
  byProxy,
}: {
  listener: LbListener;
  /** 이 리스너의 모든 멤버(`rule`이 규칙 번호) */
  members: readonly LbMemberView[];
  byProxy: boolean;
}) {
  const { t } = useTranslation();
  const name = listenerName(listener);
  const rules = listener.http?.rules ?? [];
  return rules.map((r, i) => {
    const id = `lb-r-${name}-${i}`;
    const when = [...(r.hosts?.length ? [r.hosts.join(", ")] : []), r.path_prefix ?? ""];
    return (
      <section key={i} aria-labelledby={id} className="flex flex-col gap-2 border-l-2 pl-3">
        <h3 id={id} className="text-sm font-medium">
          {t("lbProxy.ruleN", { n: i + 1 })}{" "}
          <span className="font-mono font-normal break-all">{when.join(" ").trim()}</span>
        </h3>
        <MemberTable
          labelledBy={id}
          members={members.filter((m) => m.rule === i + 1)}
          empty={t("lbProxy.noRuleMembers")}
          byProxy={byProxy}
        />
      </section>
    );
  });
}
