// 규칙 템플릿(계획 82 §6.1 템플릿 서랍): 고르면 트리를 채운다. 조건은 CLI와 같은 식 글로 두고 웹 파서로 푼다(정적 자료).
// 이름·설명은 `rules.templates.<id>.name`·`.about`. `hw`면 클러스터 기능 `hardware-health`가 있어야 고를 수 있다.
export interface RuleTemplate {
  id: string;
  /** 식 언어(맨 위 `for`는 규칙의 지속 시간) */
  when: string;
  /** 하드웨어 조건을 쓴다 */
  hw?: boolean;
}

export const TEMPLATES: readonly RuleTemplate[] = [
  { id: "nodeOverload", when: "node.cpu > 90 for 5m and node.mem_percent > 90" },
  { id: "vmStarved", when: "vm.cpu > 95 for 5m and host.cpu > 85" },
  {
    id: "hwCritical",
    when: "hw.psu_redundancy_lost or hw.fan_failed or hw.temperature(level=critical)",
    hw: true,
  },
  { id: "diskFailing", when: "hw.disk_failing(level=warning, wear_percent=90)", hw: true },
  { id: "memoryErrors", when: "hw.memory_errors(corrected_per_hour=10)", hw: true },
  { id: "uplinkLost", when: "bond_degraded or node_link_down(role=uplink)" },
  // 설계의 "로컬 풀 > 85"는 대상이 풀이라 노드 지표와 섞을 수 없다(서버 400) — 노드 데이터 파일 시스템으로 둔다.
  {
    id: "storageRisk",
    when: "node.fs_percent > 85 and node.disk_write > 200MiB/s for 5m",
  },
];
