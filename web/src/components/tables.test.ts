// 목록 틀 규칙(계획 85 틀 T1, 85-8 완료 기준): 목록 화면은 모두 공용 표 `DataTable`(찾기·정렬·열·휴대폰 카드·"주 동작 1 + ⋯")이다.
// `components/ui/table`의 `<Table>`을 바로 쓰는 곳은 아래 목록뿐 — 상세 화면·탭 안의 작은 표, 서랍·대화상자·마법사 안의 표, 차트의
// "표로 보기", 홈 대시보드(다른 가지가 맡음). 원본을 훑어 지킨다: 새 목록 화면이 `<Table>`을 바로 쓰면 이 시험이 막는다.
const sources = import.meta.glob<string>("/src/**/*.tsx", {
  query: "?raw",
  import: "default",
  eager: true,
});

/** 파일 → `<Table>` 수. 갈래는 줄 끝 말. */
const ALLOWED: Record<string, number> = {
  // 상세 화면·탭 안의 표(T2 — 한 대상의 부분: 디스크·NIC·규칙·스냅샷 …)
  "/src/vms/detail/HardwareTab.tsx": 3, // VM 하드웨어: 디스크·NIC·CD
  "/src/usb/VmUsbSection.tsx": 1, // VM 하드웨어: USB 장치(계획 187)
  "/src/usb/NodeUsbSection.tsx": 1, // 노드 하드웨어: USB 장치(계획 187)
  "/src/shares/VmSharesSection.tsx": 1, // VM 하드웨어: 공유 폴더(계획 194)
  "/src/shares/SharesPage.tsx": 1, // 공유 폴더 목록(DataTable)의 스냅샷 서랍(계획 194)
  "/src/roleMenus/RoleMenus.tsx": 1, // 역할별 메뉴: 메뉴 × 역할 격자(목록 아님)
  "/src/patches/FilesTab.tsx": 1, // 보안 패치 화면의 탭 안: 패치 원본(계획 199)
  "/src/storage/NodeFcSection.tsx": 1, // 노드 하드웨어: FC 포트(계획 189)
  "/src/vms/VmSnapshots.tsx": 1, // VM 스냅샷 탭
  "/src/vms/VmGuest.tsx": 3, // VM 게스트 탭: NIC·파일 시스템·게스트 안 상위 프로세스(계획 96)
  "/src/vms/AgentCapabilities.tsx": 1, // 에이전트 종류별 기능 비교(고정 표, 목록 아님)
  "/src/numa/VmPlacement.tsx": 1, // VM NUMA 고정
  "/src/numa/NodeTopologySection.tsx": 3, // 노드 NUMA: 호스트 노드·VM·거리
  "/src/nodes/NodeDetailPage.tsx": 1, // 노드 VM 탭
  "/src/nodes/NodeSdnSection.tsx": 1, // 노드 네트워크 탭의 SDN
  "/src/cpu/NodeCpuSection.tsx": 1, // 노드 CPU 탭
  "/src/cpu/ClusterCpuSection.tsx": 1, // 설정 › CPU 기준선의 노드별 표
  "/src/security-groups/SecurityGroupPage.tsx": 1, // 방화벽 그룹 상세의 규칙
  "/src/dr/PlanPage.tsx": 2, // DR 계획 상세: 보호 상태·VM 차례
  "/src/dr/Replicas.tsx": 2, // DR 계획 상세: 연속 복제와 그 복구 지점(대화상자, 계획 196)
  "/src/imports/ImportPage.tsx": 2, // 가져오기 상세: 디스크·NIC
  "/src/declarative/ApplySetPage.tsx": 2, // YAML 묶음 상세: 비교·대상
  "/src/vmware/MigrationPage.tsx": 1, // VMware 이전 하나의 VM(고르기는 화면이 가짐 — 실패한 것은 고른 채 남김)
  "/src/ceph/CephStatusView.tsx": 3, // Ceph 상태: MON·OSD·풀
  "/src/ceph/fs.tsx": 1, // Ceph 상태: 파일 시스템의 MDS(계획 194)
  "/src/ceph/crush.tsx": 1, // Ceph 상태: 노드별 랙·줄·방 배치(계획 131)
  "/src/sdn/SdnStatusView.tsx": 2, // SDN 상태: 중앙·섀시
  "/src/sdn/LockdownCard.tsx": 1, // SDN 잠금 카드
  "/src/sdn/WireCard.tsx": 1, // 노드 간 암호화 카드
  "/src/topology/NodeView.tsx": 1, // 네트워크 구성도의 노드 배치(네트워크 × 노드 격자)
  "/src/assistant/AiSettingsPage.tsx": 1, // 설정 › AI 도우미 사용량
  "/src/assistant/EvidenceTable.tsx": 1, // AI 도우미 답 아래 근거 표(계획 146, 대화 서랍 안)
  "/src/capacity/ForecastTab.tsx": 1, // 용량 계획(T4) 예측
  "/src/capacity/HaTab.tsx": 1, // 용량 계획(T4) HA 여유
  "/src/capacity/SimulateTab.tsx": 1, // 용량 계획(T4) 비우기 결과
  "/src/capacity/parts.tsx": 1, // 용량 계획(T4) 노드가 죽으면 옮길 VM
  "/src/capacity/PowerTab.tsx": 1, // 용량 계획(T4) 전원 탭: 노드별 대기·깨우기(계획 93-7)
  "/src/capacity/GpuRoom.tsx": 1, // 용량 계획(T4) 예측 탭의 GPU 남은 자리(계획 94)
  "/src/energy/PlanView.tsx": 1, // DPM 판단 보기(설정 › 에너지 미리 보기·전원 탭): 노드마다 후보가 아닌 까닭
  // 서랍 안의 표
  "/src/backupStores/StoreSheet.tsx": 1, // 백업 저장소 서랍: 노드별 닿음
  "/src/sdn/NetworkSheet.tsx": 2, // 네트워크 서랍: 서브넷·IP
  "/src/lb/MemberTable.tsx": 1, // 부하 분산 서랍: 리스너와 HTTP 규칙의 대상
  "/src/lb/proxy/ProxySection.tsx": 1, // 부하 분산 서랍: 프록시 VM(계획 178-2)
  "/src/lb/autoscale/AutoscaleSection.tsx": 1, // 부하 분산 서랍: 자동 확장의 복제 VM(계획 156)
  "/src/lb/monitor/MonitorTab.tsx": 1, // 부하 분산 서랍 › 모니터: 대상마다의 통신량(계획 178)
  "/src/routing/RoutersPage.tsx": 3, // 라우터 서랍: 인터페이스·경로·게이트웨이
  "/src/routing/bgp/BgpSection.tsx": 1,
  "/src/networks/zones/EvpnSection.tsx": 1, // 네트워크 영역 서랍: 노드 × 이웃의 BGP 세션(계획 185)
  "/src/rehearsal/RehearsalResult.tsx": 1, // 저장 전 미리 보기 결과: 끊길 통신·다시 맺을 통신(계획 180)
  "/src/routing/PoliciesSection.tsx": 1, // 라우터 서랍: 정책(계획 139-3)
  "/src/vmware/VmDrawer.tsx": 1, // VMware 이전 VM 서랍: 디스크
  "/src/history/ChangeTable.tsx": 1, // 변경 기록 서랍: 전·후 표
  "/src/fileRestore/FileBrowser.tsx": 1, // 백업 파일 찾아보기
  // 대화상자·마법사 안의 표
  "/src/nodes/NodeUpdatesDialog.tsx": 1,
  "/src/nodes/NodeInterfacesDialog.tsx": 2,
  "/src/nodes/NodeFenceDialog.tsx": 1,
  "/src/ceph/disks.tsx": 1, // 노드 디스크(노드 화면 대화상자)
  "/src/realms/RealmsPage.tsx": 1, // 로그인 방식 시험 단계
  "/src/realms/ScimDialog.tsx": 1, // SCIM 프로비저닝: 받은 그룹과 역할(계획 193)
  "/src/vms/VmBulkDialog.tsx": 1,
  "/src/migration/MigrationWizard.tsx": 2,
  "/src/storage/create/SanLunFinder.tsx": 2, // 풀 만들기 마법사: 찾은 LUN·훑어본 노드(계획 181)
  "/src/vmware/PreflightTable.tsx": 1,
  "/src/vmware/VmPicker.tsx": 1,
  // 차트의 범례·"표로 보기"
  "/src/charts/MetricChart.tsx": 2,
  "/src/usage/VmUsageView.tsx": 2, // VM 사용량(계획 87-6)의 표로 보기: 할당 구간·막대마다
  // 홈 대시보드(계획 85 범위 밖 — 다른 가지)
  "/src/dashboard/NodeStripWidget.tsx": 1,
  "/src/dashboard/NodesOverview.tsx": 1,
  "/src/dashboard/VmUsageWidget.tsx": 1,
  "/src/dashboard/ChainDiagram.tsx": 1,
  "/src/dashboard/ChartBasis.tsx": 1, // 확대한 차트: 산출 방법의 노드별 값
  "/src/dashboard/DetailPanel.tsx": 1, // 클러스터 정보 팝업: 노드별 Orbivisor
};

it("uses DataTable for every list screen (direct <Table> only where listed)", () => {
  const found: Record<string, number> = {};
  for (const [file, text] of Object.entries(sources)) {
    // 공용 표 자신과 그 바탕(`components/ui/table`)은 뺀다
    if (
      file.includes(".test.") ||
      file.startsWith("/src/components/ui/") ||
      file === "/src/components/data-table/DataTable.tsx"
    ) {
      continue;
    }
    const n = (text.match(/<Table[\s>]/g) ?? []).length;
    if (n > 0) {
      found[file] = n;
    }
  }
  expect(found).toEqual(ALLOWED);
});
