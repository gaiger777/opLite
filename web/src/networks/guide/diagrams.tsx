// 네트워크 쉽게 보기의 다이어그램: 손으로 그린 작은 SVG 도식(상자·선·글). 색은 테마 토큰이라 밝게·어둡게 함께 맞고, 글은 늦게 받는
// 문구 `netGuide.topic.<주제>.d.*`다. 그림은 비율을 맞추지 않는다 — 크기는 글로 적는다.
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import type { GuideTopic } from "@/networks/guide/topics";

type Tone = "plain" | "brand" | "ok" | "bad" | "warn" | "muted";

const STROKE: Record<Tone, string> = {
  plain: "var(--muted-foreground)",
  brand: "var(--brand)",
  ok: "var(--success)",
  bad: "var(--danger)",
  warn: "var(--warning)",
  muted: "var(--muted-foreground)",
};
const FILL: Record<Tone, string> = {
  plain: "var(--card)",
  brand: "var(--info-soft)",
  ok: "var(--success-soft)",
  bad: "var(--danger-soft)",
  warn: "var(--warning-soft)",
  muted: "var(--muted)",
};

/** 글 한 줄 */
function Text({
  x,
  y,
  children,
  tone,
  anchor = "middle",
  size = 11,
  bold,
}: {
  x: number;
  y: number;
  children: ReactNode;
  tone?: Tone;
  anchor?: "start" | "middle" | "end";
  size?: number;
  bold?: boolean;
}) {
  return (
    <text
      x={x}
      y={y}
      textAnchor={anchor}
      dominantBaseline="middle"
      fontSize={size}
      fontWeight={bold ? 600 : 400}
      fill={!tone || tone === "plain" ? "var(--foreground)" : STROKE[tone]}
    >
      {children}
    </text>
  );
}

/** 둥근 상자: 가운데 `label`, 그 아래 작은 `sub` */
function Box({
  x,
  y,
  w,
  h,
  tone = "plain",
  label,
  sub,
  dashed,
}: {
  x: number;
  y: number;
  w: number;
  h: number;
  tone?: Tone;
  label?: ReactNode;
  sub?: ReactNode;
  dashed?: boolean;
}) {
  const mid = y + h / 2;
  return (
    <g>
      <rect
        x={x}
        y={y}
        width={w}
        height={h}
        rx={6}
        fill={dashed ? "none" : FILL[tone]}
        stroke={STROKE[tone]}
        strokeWidth={1.25}
        strokeDasharray={dashed ? "4 3" : undefined}
      />
      {label !== undefined && (
        <Text x={x + w / 2} y={sub === undefined ? mid : mid - 7} bold={sub !== undefined}>
          {label}
        </Text>
      )}
      {sub !== undefined && (
        <Text x={x + w / 2} y={mid + 9} size={9.5} tone="muted">
          {sub}
        </Text>
      )}
    </g>
  );
}

/** 선(`head`면 끝에 화살촉). `label`은 선 가운데에서 `dy`만큼 */
function Line({
  x1,
  y1,
  x2,
  y2,
  tone = "muted",
  dashed,
  width = 1.5,
  head,
  label,
  dy = -9,
}: {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  tone?: Tone;
  dashed?: boolean;
  width?: number;
  head?: boolean;
  label?: ReactNode;
  dy?: number;
}) {
  const angle = Math.atan2(y2 - y1, x2 - x1);
  const tip = (da: number) => `${x2 - 7 * Math.cos(angle + da)},${y2 - 7 * Math.sin(angle + da)}`;
  return (
    <g>
      <line
        x1={x1}
        y1={y1}
        x2={x2}
        y2={y2}
        stroke={STROKE[tone]}
        strokeWidth={width}
        strokeDasharray={dashed ? "4 3" : undefined}
      />
      {head && <polygon points={`${x2},${y2} ${tip(0.45)} ${tip(-0.45)}`} fill={STROKE[tone]} />}
      {label !== undefined && (
        <Text x={(x1 + x2) / 2} y={(y1 + y2) / 2 + dy} size={10.5} tone={tone}>
          {label}
        </Text>
      )}
    </g>
  );
}

function Frame({ topic, h, children }: { topic: GuideTopic; h: number; children: ReactNode }) {
  const { t } = useTranslation();
  const alt = t(`netGuide.topic.${topic}.alt`);
  return (
    <svg
      data-guide-diagram={topic}
      viewBox={`0 0 520 ${h}`}
      role="img"
      aria-label={alt}
      className="h-auto w-full max-w-[560px]"
      fontFamily="inherit"
    >
      <title>{alt}</title>
      {children}
    </svg>
  );
}

function useD(topic: GuideTopic) {
  const { t } = useTranslation();
  return (key: string) => t(`netGuide.topic.${topic}.d.${key}`);
}

/** VM → NIC → (네트워크) → 브리지 → 물리 랜카드 → 스위치 */
function Overview() {
  const d = useD("overview");
  return (
    <Frame topic="overview" h={192}>
      <Box x={8} y={12} w={389} h={140} tone="muted" dashed />
      <Text x={18} y={26} anchor="start" tone="muted">
        {d("node")}
      </Text>
      <Box x={16} y={38} w={160} h={88} tone="brand" />
      <Text x={28} y={54} anchor="start" bold>
        {d("vm")}
      </Text>
      <Box x={84} y={58} w={82} h={50} label={d("nic")} sub={d("nicSub")} />
      <Line x1={166} y1={83} x2={244} y2={83} tone="brand" width={2} head label={d("net")} />
      <Box x={246} y={58} w={96} h={50} label={d("bridge")} sub={d("bridgeSub")} />
      <Line x1={342} y1={83} x2={360} y2={83} width={2} head />
      <Box x={362} y={64} w={70} h={38} tone="warn" label={d("phys")} />
      <Line x1={432} y1={83} x2={456} y2={83} width={2.5} />
      <Box x={456} y={58} w={56} h={50} label={d("switch")} />
      <Text x={260} y={176} tone="brand">
        {d("net")} = {d("netSub")}
      </Text>
    </Frame>
  );
}

/** 영역(계획 107) → 네트워크 → 서브넷, 오른쪽에 영역 종류 넷 */
function Zone() {
  const d = useD("zone");
  const kinds = ["bridge", "vxlan", "overlay", "physnet"] as const;
  return (
    <Frame topic="zone" h={232}>
      <Box x={8} y={8} w={262} h={186} tone="brand" dashed />
      <Text x={18} y={22} anchor="start" bold>
        {d("zone")}
      </Text>
      <Text x={18} y={38} anchor="start" tone="muted" size={10}>
        {d("zoneSub")}
      </Text>
      <Box x={20} y={50} w={238} h={66} />
      <Text x={30} y={64} anchor="start" bold>
        {d("net1")}
      </Text>
      <Box x={32} y={76} w={214} h={30} tone="ok" label={d("subnet1")} />
      <Box x={20} y={124} w={238} h={60} />
      <Text x={30} y={138} anchor="start" bold>
        {d("net2")}
      </Text>
      <Text x={139} y={164} tone="muted" size={10}>
        {d("subnet2")}
      </Text>
      <Text x={392} y={16} bold>
        {d("kinds")}
      </Text>
      {kinds.map((k, i) => (
        <Box
          key={k}
          x={286}
          y={28 + i * 42}
          w={226}
          h={36}
          tone={i < 2 ? "plain" : "warn"}
          label={d(k)}
          sub={d(`${k}Sub`)}
        />
      ))}
      <Text x={260} y={216} tone="muted">
        {d("note")}
      </Text>
    </Frame>
  );
}

/** 두 노드의 브리지가 같은 스위치(회사 LAN)에 */
function Bridge() {
  const d = useD("bridge");
  const node = (x: number, name: string) => (
    <g>
      <Box x={x} y={90} w={220} h={112} tone="muted" dashed />
      <Text x={x + 10} y={102} anchor="start" tone="muted" size={10}>
        {name}
      </Text>
      <Box x={x + 20} y={112} w={180} h={28} tone="brand" label={d("bridge")} />
      <Line x1={x + 65} y1={164} x2={x + 65} y2={140} />
      <Line x1={x + 155} y1={164} x2={x + 155} y2={140} />
      <Box x={x + 30} y={164} w={70} h={28} label={d("vm")} />
      <Box x={x + 120} y={164} w={70} h={28} label={d("vm")} />
    </g>
  );
  return (
    <Frame topic="bridge" h={232}>
      <Box x={20} y={12} w={110} h={36} label={d("router")} />
      <Line x1={130} y1={30} x2={180} y2={30} width={2} />
      <Box x={180} y={12} w={160} h={36} tone="warn" label={d("switch")} />
      <Line x1={340} y1={30} x2={400} y2={30} width={2} />
      <Box x={400} y={12} w={70} h={36} label={d("pc")} />
      <Line x1={130} y1={112} x2={230} y2={48} width={2} />
      <Line x1={390} y1={112} x2={290} y2={48} width={2} />
      {node(20, d("node1"))}
      {node(280, d("node2"))}
      <Text x={260} y={220} tone="muted">
        {d("note")}
      </Text>
    </Frame>
  );
}

/** 태그 10·20이 한 선(trunk)으로 스위치까지 가서 나뉨 */
function Vlan() {
  const d = useD("vlan");
  return (
    <Frame topic="vlan" h={236}>
      <Box x={8} y={8} w={248} h={188} tone="muted" dashed />
      <Text x={18} y={22} anchor="start" tone="muted" size={10}>
        {d("node")}
      </Text>
      <Box x={20} y={34} w={112} h={30} tone="brand" label={d("vm10")} />
      <Box x={20} y={146} w={112} h={30} tone="ok" label={d("vm20")} />
      <Line x1={132} y1={49} x2={146} y2={94} tone="brand" width={2} />
      <Line x1={132} y1={161} x2={146} y2={116} tone="ok" width={2} />
      <Box x={146} y={80} w={100} h={50} label={d("bridge")} sub={d("bridgeSub")} />
      <Line x1={246} y1={101} x2={380} y2={101} tone="brand" width={2.5} />
      <Line x1={246} y1={109} x2={380} y2={109} tone="ok" width={2.5} />
      <Text x={313} y={86} size={10.5}>
        {d("trunk")}
      </Text>
      <Box x={380} y={80} w={60} h={50} tone="warn" label={d("switch")} />
      <Line x1={410} y1={80} x2={410} y2={46} tone="brand" width={2} />
      <Line x1={410} y1={130} x2={410} y2={164} tone="ok" width={2} />
      <Box x={356} y={16} w={108} h={30} tone="brand" label={d("net10")} />
      <Box x={356} y={164} w={108} h={30} tone="ok" label={d("net20")} />
      <Text x={260} y={220} tone="muted">
        {d("note")}
      </Text>
    </Frame>
  );
}

/** 두 노드를 기존 망 위의 터널로 잇고, 패킷을 바깥 머리로 싼다 */
function Vxlan() {
  const d = useD("vxlan");
  const node = (x: number, name: string) => (
    <g>
      <Box x={x} y={8} w={150} h={120} tone="muted" dashed />
      <Text x={x + 10} y={22} anchor="start" tone="muted" size={10}>
        {name}
      </Text>
      <Box x={x + 32} y={34} w={86} h={28} tone="brand" label={d("vm")} />
      <Line x1={x + 75} y1={62} x2={x + 75} y2={82} />
      <Box x={x + 22} y={82} w={106} h={30} label={d("bridge")} />
    </g>
  );
  return (
    <Frame topic="vxlan" h={214}>
      {node(8, d("node1"))}
      {node(362, d("node2"))}
      <rect
        x={136}
        y={88}
        width={248}
        height={18}
        rx={9}
        fill="var(--info-soft)"
        stroke="var(--brand)"
        strokeDasharray="5 3"
        strokeWidth={1.5}
      />
      <Text x={260} y={74} tone="brand" size={10.5}>
        {d("tunnel")}
      </Text>
      <Box x={180} y={116} w={160} h={28} tone="muted" label={d("underlay")} />
      <Line x1={158} y1={130} x2={180} y2={130} width={2} />
      <Line x1={340} y1={130} x2={362} y2={130} width={2} />
      <Box x={90} y={168} w={76} h={30} tone="warn" label={d("outer")} />
      <Box x={166} y={168} w={200} h={30} tone="brand" label={d("inner")} />
      <Text x={376} y={183} anchor="start" bold>
        {d("total")}
      </Text>
    </Frame>
  );
}

/** 두 SDN 네트워크 + 가상 라우터 + 외부 네트워크·유동 IP + 내장 DHCP */
function Sdn() {
  const d = useD("sdn");
  return (
    <Frame topic="sdn" h={226}>
      <Box x={16} y={16} w={210} h={26} tone="brand" label={d("netA")} />
      <Line x1={66} y1={42} x2={66} y2={56} />
      <Line x1={176} y1={42} x2={176} y2={56} />
      <Box x={36} y={56} w={60} h={24} label={d("vm")} />
      <Box x={146} y={56} w={60} h={24} label={d("vm")} />
      <Box x={16} y={100} w={210} h={26} tone="ok" dashed label={d("dhcp")} />
      <Box x={16} y={150} w={210} h={26} tone="brand" label={d("netB")} />
      <Line x1={121} y1={176} x2={121} y2={190} />
      <Box x={91} y={190} w={60} h={24} label={d("vm")} />
      <Line x1={226} y1={29} x2={270} y2={92} width={2} />
      <Line x1={226} y1={163} x2={270} y2={114} width={2} />
      <Box x={270} y={78} w={90} h={50} tone="warn" label={d("router")} />
      <Line x1={360} y1={103} x2={398} y2={103} width={2} head label={d("snat")} />
      <Box x={400} y={84} w={112} h={38} tone="muted" label={d("ext")} />
      <Line x1={456} y1={84} x2={456} y2={48} width={2} />
      <Box x={400} y={16} w={112} h={32} label={d("out")} />
      <Box x={400} y={140} w={112} h={28} tone="ok" dashed label={d("fip")} />
    </Frame>
  );
}

/** 노드 안의 SDN이 physnet 브리지를 거쳐 물리망으로 */
function Provider() {
  const d = useD("provider");
  return (
    <Frame topic="provider" h={204}>
      <Box x={8} y={8} w={320} h={150} tone="muted" dashed />
      <Text x={18} y={22} anchor="start" tone="muted" size={10}>
        {d("node")}
      </Text>
      <Box x={24} y={34} w={150} h={108} tone="brand" />
      <Text x={36} y={48} anchor="start" bold>
        {d("sdn")}
      </Text>
      <Box x={40} y={60} w={120} h={26} label={d("vm")} />
      <Box x={40} y={102} w={120} h={26} label={d("router")} />
      <Line x1={160} y1={73} x2={222} y2={96} width={2} />
      <Line x1={160} y1={115} x2={222} y2={108} width={2} />
      <Box x={222} y={74} w={100} h={56} tone="warn" label={d("physnet")} sub={d("physnetSub")} />
      <Line x1={322} y1={102} x2={380} y2={102} width={2.5} />
      <Box x={380} y={74} w={132} h={56} label={d("lan")} />
      <Text x={446} y={146} size={10.5}>
        {d("flat")}
      </Text>
      <Text x={446} y={162} size={10.5}>
        {d("vlan")}
      </Text>
      <Text x={446} y={188} tone="ok" size={10.5}>
        {d("fip")}
      </Text>
    </Frame>
  );
}

/** 서브넷 안의 VM, 게이트웨이(문), 다른 망, DNS 물어보기 */
function Subnet() {
  const d = useD("subnet");
  return (
    <Frame topic="subnet" h={232}>
      <Box x={8} y={8} w={300} h={140} tone="brand" dashed />
      <Text x={20} y={24} anchor="start" bold>
        {d("subnet")}
      </Text>
      <Text x={20} y={42} anchor="start" tone="muted" size={10}>
        {d("range")}
      </Text>
      <Box x={24} y={60} w={90} h={28} label={d("vm1")} />
      <Box x={24} y={104} w={90} h={28} label={d("vm2")} />
      <Line x1={114} y1={74} x2={260} y2={80} head />
      <Line x1={114} y1={118} x2={260} y2={94} head />
      <Box x={262} y={60} w={96} h={50} tone="warn" label={d("gw")} sub={d("gwSub")} />
      <Line x1={358} y1={85} x2={408} y2={85} width={2} head />
      <Box x={410} y={60} w={102} h={50} label={d("out")} />
      <Line x1={46} y1={132} x2={46} y2={182} tone="ok" dashed head />
      <Line x1={86} y1={182} x2={86} y2={134} tone="ok" dashed head />
      <Text x={126} y={164} anchor="start" tone="ok" size={10.5}>
        {d("ask")}
      </Text>
      <Text x={126} y={200} anchor="start" tone="ok" size={10.5}>
        {d("answer")}
      </Text>
      <Box x={16} y={184} w={100} h={32} tone="ok" label={d("dns")} />
    </Frame>
  );
}

/** 왼쪽 DHCP 묻고 답하기, 오른쪽 첫 부팅 설정의 고정 주소 */
function Addressing() {
  const d = useD("addressing");
  return (
    <Frame topic="addressing" h={200}>
      <Text x={130} y={16} bold>
        {d("dhcpTitle")}
      </Text>
      <Text x={390} y={16} bold>
        {d("staticTitle")}
      </Text>
      <Line x1={260} y1={8} x2={260} y2={190} dashed />
      <Box x={16} y={60} w={72} h={40} tone="brand" label={d("vm")} />
      <Box x={168} y={60} w={80} h={40} tone="ok" label={d("server")} />
      <Line x1={88} y1={70} x2={166} y2={70} tone="brand" head label={d("ask")} dy={-20} />
      <Line x1={168} y1={90} x2={90} y2={90} tone="ok" head label={d("answer")} dy={26} />
      <Text x={130} y={150} tone="muted" size={10}>
        {d("who")}
      </Text>
      <Box x={320} y={36} w={140} h={42} tone="warn" label={d("ci")} sub={d("ciSub")} />
      <Line x1={390} y1={78} x2={390} y2={114} tone="warn" head />
      <Text x={398} y={96} anchor="start" tone="muted" size={10}>
        {d("write")}
      </Text>
      <Box x={320} y={116} w={140} h={56} tone="brand" />
      <Text x={330} y={128} anchor="start" size={10} bold>
        {d("vm")}
      </Text>
      <Text x={390} y={146}>
        {d("fixed")}
      </Text>
      <Text x={390} y={162} tone="muted" size={9.5}>
        {d("fixedSub")}
      </Text>
    </Frame>
  );
}

/** 1500 관: 머리 50 + 1450은 들어가고, 머리 50 + 1500은 넘침 */
function Mtu() {
  const d = useD("mtu");
  return (
    <Frame topic="mtu" h={188}>
      <Text x={240} y={16} tone="muted">
        {d("pipe")}
      </Text>
      <Box x={36} y={32} w={408} h={42} tone="muted" dashed />
      <Box x={40} y={38} w={60} h={30} tone="warn" label={d("head")} />
      <Box x={100} y={38} w={340} h={30} tone="brand" label={d("fit")} />
      <Text x={452} y={53} anchor="start" tone="ok" bold>
        ✓ {d("ok")}
      </Text>
      <Box x={36} y={98} w={408} h={42} tone="muted" dashed />
      <Box x={40} y={104} w={60} h={30} tone="warn" label={d("head")} />
      <Box x={100} y={104} w={380} h={30} tone="bad" label={d("over")} />
      <Text x={496} y={119} tone="bad" bold size={14}>
        ✕
      </Text>
      <Text x={240} y={162} tone="bad">
        {d("bad")}
      </Text>
    </Frame>
  );
}

/** 밖 → 보안 그룹(벽) → VM, 오른쪽에 규칙 */
function SecurityGroup() {
  const d = useD("securityGroup");
  return (
    <Frame topic="securityGroup" h={180}>
      <Box x={8} y={40} w={50} h={110} tone="muted" dashed label={d("outside")} />
      <Text x={170} y={20} tone="warn" bold>
        {d("sg")}
      </Text>
      <Box x={160} y={30} w={20} h={130} tone="warn" />
      <Box x={196} y={56} w={96} h={70} tone="brand" label={d("vm")} />
      <Line x1={58} y1={62} x2={194} y2={70} tone="ok" width={2} head />
      <Text x={64} y={52} anchor="start" tone="ok" size={10.5}>
        {d("in80")}
      </Text>
      <Line x1={58} y1={100} x2={156} y2={100} tone="bad" width={2} head />
      <Text x={64} y={90} anchor="start" tone="bad" size={10.5}>
        {d("in22")}
      </Text>
      <Line x1={196} y1={116} x2={60} y2={130} tone="ok" head />
      <Text x={64} y={146} anchor="start" tone="ok" size={10.5}>
        {d("out")}
      </Text>
      <Box x={304} y={30} w={208} h={130} />
      <Text x={312} y={48} anchor="start" bold>
        {d("rules")}
      </Text>
      <Text x={312} y={74} anchor="start" size={10}>
        {d("r1")}
      </Text>
      <Text x={312} y={96} anchor="start" size={10}>
        {d("r2")}
      </Text>
      <Text x={312} y={130} anchor="start" size={10} tone="muted">
        {d("rest")}
      </Text>
    </Frame>
  );
}

const CHOICES = [1, 2, 3, 4, 5, 6];

/** 상황 → 고를 종류 */
function Choose() {
  const d = useD("choose");
  return (
    <Frame topic="choose" h={8 + CHOICES.length * 34}>
      {CHOICES.map((n, i) => {
        const y = 8 + i * 34;
        return (
          <g key={n}>
            <Box x={8} y={y} w={300} h={26} label={d(`q${n}`)} />
            <Line x1={308} y1={y + 13} x2={350} y2={y + 13} tone="brand" head />
            <Box x={352} y={y} w={160} h={26} tone="brand" label={d(`a${n}`)} />
          </g>
        );
      })}
    </Frame>
  );
}

const DIAGRAMS: Record<GuideTopic, () => ReactNode> = {
  overview: Overview,
  zone: Zone,
  bridge: Bridge,
  vlan: Vlan,
  vxlan: Vxlan,
  sdn: Sdn,
  provider: Provider,
  subnet: Subnet,
  addressing: Addressing,
  mtu: Mtu,
  securityGroup: SecurityGroup,
  choose: Choose,
};

/** 주제 `topic`의 그림 */
export function GuideDiagram({ topic }: { topic: GuideTopic }) {
  const Drawn = DIAGRAMS[topic];
  return <Drawn />;
}
