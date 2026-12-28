import i18n from "@/i18n";
import { describeTree, hwConditionText } from "@/rules/describe";
import { parse } from "@/rules/expr";
import { fromTerm, type Leaf } from "@/rules/tree";

// 계획 82-6 §6.1 "문장으로": 하드웨어 조건과 새 지표를 쉬운 말로(ko/en).
const lines = (lng: string, expr: string) =>
  describeTree(fromTerm(parse(expr)), i18n.getFixedT(lng)).map(
    (l) => `${"  ".repeat(l.depth)}${l.text}`,
  );

it("says hardware conditions in plain Korean", () => {
  expect(
    lines("ko", "node.cpu > 90 for 5m and (node.mem_percent > 95 or hw.psu_redundancy_lost)"),
  ).toEqual([
    "5분 동안 CPU가 90%를 초과하고,",
    "  메모리 사용률이 95%를 초과하거나",
    "  전원 공급 장치 이중화가 상실되면",
    "경보가 발생합니다.",
  ]);
  expect(
    lines(
      "ko",
      "hw.fan_failed or hw.temperature(level=critical) or hw.disk_failing(level=warning, wear_percent=90) or hw.raid_degraded",
    ),
  ).toEqual([
    "팬이 고장 나거나",
    "온도가 위험 단계이거나",
    "디스크에 고장 징후가 있거나 마모가 90% 이상이거나",
    "RAID가 저하되면",
    "경보가 발생합니다.",
  ]);
  expect(
    lines(
      "ko",
      "hw.memory_errors(corrected_per_hour=10) or hw.bmc_unreachable or hw.sensor(kinds=[voltage, chassis], level=critical)",
    ),
  ).toEqual([
    "메모리 정정 불가 오류가 있거나 정정 오류가 시간당 10개 이상이거나",
    "BMC에 연결할 수 없거나",
    "전압·섀시 센서가 위험 단계면",
    "경보가 발생합니다.",
  ]);
  expect(
    lines(
      "ko",
      "node.temp_max > 80 and node.net_errors > 10 and hw.event(level=critical) within 10m",
    ),
  ).toEqual([
    "CPU·보드 최고 온도가 80°C를 초과하고,",
    "포트 오류가 초당 10개를 초과하고,",
    "지난 10분 이내에 위험 하드웨어 이벤트가 있었으면",
    "경보가 발생합니다.",
  ]);
  expect(lines("ko", "node_power_off")).toEqual([
    "노드 전원이 꺼져 있으면(BMC 확인)",
    "경보가 발생합니다.",
  ]);
  expect(lines("ko", "node_link_down(role=uplink, speed_drop=true)")[0]).toBe(
    "업링크가 끊기거나 속도가 낮아지면",
  );
  expect(lines("ko", "vm.cpu > 90 and host.hw.fan_failed")).toEqual([
    "CPU가 90%를 초과하고,",
    "호스트 노드의 팬이 고장 나면",
    "경보가 발생합니다.",
  ]);
});

it("says hardware conditions in English", () => {
  expect(
    lines("en", "node.cpu > 90 for 5m and (node.mem_percent > 95 or hw.psu_redundancy_lost)"),
  ).toEqual([
    "Alert when:",
    "  CPU is above 90% for 5 min, and",
    "    memory use is above 95%, or",
    "    power supply redundancy is lost",
  ]);
  expect(
    lines(
      "en",
      "hw.sensor(level=warning) or hw.event(level=critical) within 10m or hw.memory_errors(corrected_per_hour=0)",
    ),
  ).toEqual([
    "Alert when:",
    "  a sensor (Voltage/Processor/Chassis/Other) is at warning or worse, or",
    "  there was a critical hardware event in the last 10 min, or",
    "  memory has an uncorrectable error",
  ]);
});

it("names a single hardware condition for the rule list", () => {
  const t = i18n.getFixedT("ko");
  const text = (expr: string) => hwConditionText(t, parse(expr) as unknown as Leaf);
  expect(text("hw.disk_failing(level=warning, wear_percent=90)")).toBe(
    "디스크 고장 징후 (주의 이상 · 마모 90%)",
  );
  expect(text("hw.memory_errors(corrected_per_hour=0)")).toBe("메모리 오류 (정정 불가만)");
  expect(text("hw.psu_redundancy_lost")).toBe("전원 이중화 상실");
  expect(text("node_offline")).toBeNull();
});
