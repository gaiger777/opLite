import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { UsageMeter } from "@/components/UsageMeter";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { errorMessage } from "@/i18n/errors";
import { formatCapacity } from "@/lib/format";
import { LEGACY_CPU_WARN_RATIO } from "@/physical/capacity";
import { vcpus } from "@/vms/VmListPage";

/** QEMU가 떠 있는 단계. 실패한 VM도 `status.node`가 남으므로 단계로 거른다. */
const ACTIVE: Vm["status"]["phase"][] = ["starting", "running", "stopping", "migrating"];

/** 노드에서 시작 중·실행 중·정지 중·옮기는 중(원본 노드)인 VM이 쓰는 vCPU와 메모리 */
export function usage(node: Node, vms: Vm[]) {
  const here = vms.filter((vm) => vm.status.node === node.id && ACTIVE.includes(vm.status.phase));
  return {
    vms: here.length,
    vcpus: here.reduce((sum, vm) => sum + vcpus(vm), 0),
    memoryMib: here.reduce((sum, vm) => sum + vm.spec.memory_mib, 0),
  };
}

/** 온라인 노드(위트니스 빼고)의 CPU·메모리와 거기서 도는 VM이 나눠 받은 양 */
export function clusterCapacity(nodes: Node[], vms: Vm[]) {
  const hosts = nodes.filter((n) => n.status.online && !n.spec.witness);
  const used = hosts.map((n) => usage(n, vms));
  return {
    cpus: hosts.reduce((sum, n) => sum + n.status.cpus, 0),
    vcpus: used.reduce((sum, u) => sum + u.vcpus, 0),
    memoryMib: hosts.reduce((sum, n) => sum + n.status.memory_mib, 0),
    usedMib: used.reduce((sum, u) => sum + u.memoryMib, 0),
  };
}

/**
 * 클러스터 용량(설계 §8.1): 온라인 노드의 CPU 코어와 메모리 가운데 도는 VM에 나눠 준 몫. 풀 사용률은
 * `PoolUsageWidget`이 따로 그린다. 노드·VM 목록은 watch라 새 요청이 없다.
 */
export function CapacityWidget() {
  const { t } = useTranslation();
  const nodes = useList("node");
  const vms = useList("vm");
  let body: React.ReactNode;
  if (!nodes.data || !vms.data) {
    const failed = [nodes, vms].find((q) => q.isError);
    body = (
      <p className="text-sm text-muted-foreground">
        {failed ? errorMessage(t, failed.error) : t("common.loading")}
      </p>
    );
  } else {
    const cap = clusterCapacity(nodes.data, vms.data);
    body = (
      <div className="flex flex-col gap-4">
        <UsageMeter
          label={t("capacity.vcpus")}
          rows={[
            {
              // 도는 VM의 몫이다 — 홈의 "할당"(있는 모든 VM)과 다른 수라 "실행 중"이라 부른다
              name: t("home.running"),
              value: cap.vcpus,
              total: cap.cpus,
              text: t("capacity.vcpusOf", { used: cap.vcpus, total: cap.cpus }),
              limit: LEGACY_CPU_WARN_RATIO,
            },
          ]}
        />
        <UsageMeter
          label={t("capacity.memory")}
          rows={[
            {
              // 도는 VM의 몫이다 — 홈의 "할당"(있는 모든 VM)과 다른 수라 "실행 중"이라 부른다
              name: t("home.running"),
              value: cap.usedMib,
              total: cap.memoryMib,
              text: `${formatCapacity(cap.usedMib)} / ${formatCapacity(cap.memoryMib)}`,
            },
          ]}
        />
      </div>
    );
  }
  return <WidgetCard title={t("capacity.title")}>{body}</WidgetCard>;
}
