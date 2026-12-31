// 도움말 그림(계획 77-4, 진단 §2.0·§2.7~§2.10): 손으로 그린 작은 SVG 도식. 색은 테마 토큰(밝게·어둡게 함께),
// 글은 늦게 받는 문구 `helpInfo.diagram.<그림>.*`. 도움말 패널과 빈 상태가 늦게 읽는다(`help/Diagram.tsx`).
import { useTranslation } from "react-i18next";

import type { DiagramId } from "@/help/diagramIds";
import { FlowDiagram } from "@/help/diagrams/Flow";
import { type FlowId, FLOWS } from "@/help/diagrams/flows";

type Tone = "plain" | "brand" | "ok" | "bad" | "warn" | "muted";

const STROKE: Record<Tone, string> = {
  plain: "var(--border)",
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
function L({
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
  children: React.ReactNode;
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
      fill={
        tone === "muted"
          ? "var(--muted-foreground)"
          : tone && tone !== "plain"
            ? STROKE[tone]
            : "var(--foreground)"
      }
    >
      {children}
    </text>
  );
}

/** 그림 아래의 긴 설명: 그림 너비 안에서 줄을 바꾼다(SVG 글은 저절로 바뀌지 않는다). 세 줄까지 */
function Note({ y, children, plain }: { y: number; children: React.ReactNode; plain?: boolean }) {
  return (
    <foreignObject x={10} y={y} width={300} height={44}>
      <p
        className={`m-0 text-center break-keep text-balance ${plain ? "text-foreground" : "text-muted-foreground"}`}
        style={{ fontSize: 10, lineHeight: 1.4 }}
      >
        {children}
      </p>
    </foreignObject>
  );
}

/** 둥근 상자(가운데 글은 `label`) */
function Box({
  x,
  y,
  w,
  h,
  tone = "plain",
  label,
  dashed,
  labelY,
}: {
  x: number;
  y: number;
  w: number;
  h: number;
  tone?: Tone;
  label?: React.ReactNode;
  dashed?: boolean;
  /** 글의 세로 위치(기본은 가운데) */
  labelY?: number;
}) {
  return (
    <g>
      <rect
        x={x}
        y={y}
        width={w}
        height={h}
        rx={6}
        fill={FILL[tone]}
        stroke={STROKE[tone === "plain" ? "muted" : tone]}
        strokeWidth={1.25}
        strokeDasharray={dashed ? "4 3" : undefined}
      />
      {label !== undefined && (
        <L x={x + w / 2} y={labelY ?? y + h / 2} size={10.5}>
          {label}
        </L>
      )}
    </g>
  );
}

/** 화살표(끝에 머리). `label`은 선 가운데 위에 */
function Arrow({
  x1,
  y1,
  x2,
  y2,
  tone = "muted",
  label,
  dashed,
  labelDy = -8,
}: {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  tone?: Tone;
  label?: React.ReactNode;
  dashed?: boolean;
  labelDy?: number;
}) {
  const angle = Math.atan2(y2 - y1, x2 - x1);
  const head = (da: number) => `${x2 - 7 * Math.cos(angle + da)},${y2 - 7 * Math.sin(angle + da)}`;
  return (
    <g>
      <line
        x1={x1}
        y1={y1}
        x2={x2}
        y2={y2}
        stroke={STROKE[tone]}
        strokeWidth={1.5}
        strokeDasharray={dashed ? "4 3" : undefined}
      />
      <polygon points={`${x2},${y2} ${head(0.45)} ${head(-0.45)}`} fill={STROKE[tone]} />
      {label !== undefined && (
        <L x={(x1 + x2) / 2} y={(y1 + y2) / 2 + labelDy} size={10} tone={tone}>
          {label}
        </L>
      )}
    </g>
  );
}

/** 단계 번호 동그라미 */
function Step({ x, y, n }: { x: number; y: number; n: number }) {
  return (
    <g>
      <circle cx={x} cy={y} r={8} fill="var(--brand)" />
      <L x={x} y={y + 0.5} size={10} bold>
        <tspan fill="var(--brand-foreground)">{n}</tspan>
      </L>
    </g>
  );
}

/** 작은 VM 칸 */
function Vm({
  x,
  y,
  tone = "brand",
  label = "VM",
}: {
  x: number;
  y: number;
  tone?: Tone;
  label?: string;
}) {
  return <Box x={x} y={y} w={34} h={18} tone={tone} label={label} />;
}

function Frame({
  id,
  h = 170,
  children,
}: {
  id: DiagramId;
  h?: number;
  children: React.ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <svg
      data-diagram={id}
      viewBox={`0 0 320 ${h}`}
      role="img"
      aria-label={t(`helpInfo.diagram.${id}.alt`)}
      className="mx-auto h-auto w-full max-w-[420px]"
      fontFamily="inherit"
    >
      {children}
    </svg>
  );
}

function useD(id: DiagramId) {
  const { t } = useTranslation();
  return (key: string) => t(`helpInfo.diagram.${id}.${key}`);
}

/** HA·장애 노드 차단: 노드가 죽음 → 차단 → 다른 노드에서 다시 켬 */
function HaFencing() {
  const d = useD("haFencing");
  return (
    <Frame id="haFencing">
      <Step x={14} y={14} n={1} />
      <L x={28} y={14} anchor="start" size={10}>
        {d("step1")}
      </L>
      <Box x={10} y={30} w={90} h={70} tone="bad" label={d("nodeA")} labelY={44} />
      <Vm x={38} y={58} tone="muted" />
      <L x={55} y={88} tone="bad" size={10}>
        {d("dead")}
      </L>
      <Step x={130} y={14} n={2} />
      <L x={144} y={14} anchor="start" size={10}>
        {d("step2")}
      </L>
      <Box x={118} y={48} w={84} h={34} tone="warn" label={d("fence")} />
      <Arrow x1={102} y1={65} x2={116} y2={65} tone="warn" />
      <Step x={222} y={110} n={3} />
      <Box x={220} y={30} w={90} h={70} tone="ok" label={d("nodeB")} labelY={44} />
      <Vm x={248} y={58} tone="ok" />
      <Arrow x1={204} y1={65} x2={218} y2={65} tone="ok" />
      <L x={236} y={110} anchor="start" size={10}>
        {d("step3")}
      </L>
      <L x={160} y={140} tone="muted" size={10}>
        {d("note")}
      </L>
      <L x={160} y={156} tone="muted" size={10}>
        {d("note2")}
      </L>
    </Frame>
  );
}

/** HA 검사: 노드는 살아 있지만 스위치·스토리지에 닿지 못함 → 기다림 → VM을 닿는 노드로 */
function HaCheck() {
  const d = useD("haCheck");
  return (
    <Frame id="haCheck">
      <Step x={112} y={14} n={1} />
      <L x={126} y={14} anchor="start" size={10}>
        {d("step1")}
      </L>
      <Box x={10} y={30} w={84} h={62} tone="warn" label={d("nodeA")} labelY={44} />
      <Vm x={35} y={62} tone="muted" />
      <Box x={122} y={38} w={76} h={44} label={d("device")} labelY={53} />
      <L x={160} y={69} size={9.5} tone="muted">
        {d("device2")}
      </L>
      <Box x={226} y={30} w={84} h={62} tone="ok" label={d("nodeB")} labelY={44} />
      <Vm x={251} y={62} tone="ok" />
      <Arrow x1={96} y1={60} x2={120} y2={60} tone="bad" dashed />
      <path d="M103 55 l9 10 m0 -10 l-9 10" stroke="var(--danger)" strokeWidth={2} />
      <Arrow x1={224} y1={60} x2={200} y2={60} tone="ok" />
      <Step x={40} y={108} n={2} />
      <L x={54} y={108} anchor="start" size={10}>
        {d("step2")}
      </L>
      <path d="M22 94 V122 H268" fill="none" stroke="var(--brand)" strokeWidth={1.5} />
      <Arrow x1={268} y1={122} x2={268} y2={95} tone="brand" />
      <Step x={146} y={108} n={3} />
      <L x={160} y={108} anchor="start" size={10}>
        {d("step3")}
      </L>
      <L x={160} y={142} tone="muted" size={10}>
        {d("note")}
      </L>
      <L x={160} y={157} tone="muted" size={10}>
        {d("note2")}
      </L>
    </Frame>
  );
}

/** 백업 전체 1번 + 증분(바뀐 부분) 사슬 */
function BackupChain() {
  const d = useD("backupChain");
  const inc = [0, 1, 2, 3];
  return (
    <Frame id="backupChain" h={164}>
      <Box x={10} y={30} w={70} h={56} tone="brand" label={d("full")} labelY={50} />
      <L x={45} y={70} size={9.5} tone="muted">
        {d("fullSize")}
      </L>
      {inc.map((i) => (
        <g key={i}>
          <Arrow x1={82 + i * 58} y1={58} x2={96 + i * 58} y2={58} />
          <Box x={98 + i * 58} y={42} w={40} h={32} tone="ok" label={d("inc")} />
        </g>
      ))}
      <L x={160} y={104} size={10}>
        {d("restore")}
      </L>
      <Note y={116}>{d("note")}</Note>
    </Frame>
  );
}

/** 원격 복제·DR: 사이트 둘 */
function ReplicationDr() {
  const d = useD("replicationDr");
  return (
    <Frame id="replicationDr" h={160}>
      <Box x={10} y={20} w={96} h={90} tone="brand" label={d("siteA")} labelY={34} />
      <Vm x={18} y={50} />
      <Vm x={62} y={50} />
      <L x={58} y={92} size={10} tone="muted">
        {d("running")}
      </L>
      <Box x={214} y={20} w={96} h={90} dashed label={d("siteB")} labelY={34} />
      <Vm x={222} y={50} tone="muted" label={d("copy")} />
      <Vm x={266} y={50} tone="muted" label={d("copy")} />
      <L x={262} y={92} size={10} tone="muted">
        {d("standby")}
      </L>
      <Arrow x1={108} y1={52} x2={212} y2={52} tone="brand" label={d("replicate")} />
      <Arrow
        x1={212}
        y1={84}
        x2={108}
        y2={84}
        tone="ok"
        dashed
        label={d("failback")}
        labelDy={10}
      />
      <L x={160} y={134} size={10}>
        {d("note")}
      </L>
      <L x={160} y={150} size={10} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** SDN: 노드들 위의 가상 스위치, 라우터, SNAT, 유동 IP */
function Sdn() {
  const d = useD("sdn");
  return (
    <Frame id="sdn" h={180}>
      {[0, 1, 2].map((i) => (
        <g key={i}>
          <Box
            x={10 + i * 70}
            y={120}
            w={62}
            h={50}
            tone="plain"
            label={`${d("node")} ${i + 1}`}
            labelY={160}
          />
          <Vm x={24 + i * 70} y={126} />
          <line
            x1={41 + i * 70}
            y1={126}
            x2={41 + i * 70}
            y2={96}
            stroke="var(--brand)"
            strokeWidth={1.25}
          />
        </g>
      ))}
      <Box x={10} y={80} w={202} h={16} tone="brand" label={d("switch")} />
      <Box x={232} y={76} w={78} h={24} tone="warn" label={d("router")} />
      <Arrow x1={212} y1={88} x2={230} y2={88} tone="warn" />
      <Arrow x1={271} y1={74} x2={271} y2={44} tone="warn" />
      <L x={265} y={59} anchor="end" size={10} tone="warn">
        {d("snat")}
      </L>
      <Box x={232} y={10} w={78} h={32} tone="muted" label={d("internet")} />
      <L x={10} y={22} size={10} anchor="start">
        {d("note")}
      </L>
      <L x={10} y={42} size={10} anchor="start" tone="ok">
        {d("floating")}
      </L>
    </Frame>
  );
}

/** 라우터: 사설망끼리 잇고, SNAT으로 밖에 내보낸다 */
function Router() {
  const d = useD("router");
  return (
    <Frame id="router" h={180}>
      {[0, 1].map((i) => (
        <g key={i}>
          <Box x={10} y={10 + i * 66} w={112} h={52} tone="brand" />
          <L x={66} y={22 + i * 66} size={10}>
            {`${d("network")} ${i + 1}`}
          </L>
          <Vm x={26} y={34 + i * 66} />
          <Vm x={72} y={34 + i * 66} />
        </g>
      ))}
      <Arrow x1={138} y1={56} x2={124} y2={36} tone="brand" />
      <Arrow x1={138} y1={82} x2={124} y2={102} tone="brand" />
      <Box x={138} y={52} w={74} h={34} tone="warn" label={d("router")} />
      <Arrow x1={214} y1={69} x2={250} y2={69} tone="warn" label={d("snat")} />
      <Box x={252} y={52} w={60} h={34} tone="muted" label={d("internet")} />
      <L x={160} y={148} size={10}>
        {d("note")}
      </L>
      <L x={160} y={166} size={10} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** 유동 IP: 바깥 주소 하나를 VM 하나에 1:1로 묶어 밖에서 들어오게 한다 */
function FloatingIp() {
  const d = useD("floatingIp");
  return (
    <Frame id="floatingIp" h={180}>
      <Box x={8} y={24} w={60} h={34} tone="muted" label={d("internet")} />
      <Arrow x1={70} y1={41} x2={94} y2={41} tone="ok" />
      <Box x={96} y={16} w={100} h={50} tone="ok" />
      <L x={146} y={32} size={10.5}>
        {d("floating")}
      </L>
      <L x={146} y={50} size={10}>
        203.0.113.100
      </L>
      <Arrow x1={198} y1={41} x2={234} y2={41} tone="ok" label={d("oneToOne")} />
      <Box x={236} y={16} w={76} h={50} tone="brand" />
      <L x={274} y={32} size={10.5}>
        VM 1
      </L>
      <L x={274} y={50} size={10}>
        10.10.0.5
      </L>
      <Box x={236} y={82} w={76} h={42} tone="plain" />
      <L x={274} y={95} size={10.5}>
        VM 2
      </L>
      <L x={274} y={112} size={10}>
        10.10.0.6
      </L>
      <L x={226} y={103} anchor="end" size={10} tone="muted">
        {d("without")}
      </L>
      <L x={160} y={148} size={10}>
        {d("note")}
      </L>
      <L x={160} y={166} size={10} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** 부하 분산: 주소 하나(VIP)로 온 연결을 여러 VM에 나누고, 죽은 VM은 뺀다 */
function LoadBalancer() {
  const d = useD("loadBalancer");
  return (
    <Frame id="loadBalancer" h={180}>
      <Box x={8} y={52} w={72} h={34} tone="muted" label={d("client")} />
      <Arrow x1={82} y1={69} x2={104} y2={69} tone="brand" />
      <Box x={106} y={44} w={92} h={50} tone="warn" />
      <L x={152} y={60} size={10.5}>
        {d("lb")}
      </L>
      <L x={152} y={78} size={10}>
        {d("vip")}
      </L>
      {[0, 1, 2].map((i) => {
        const dead = i === 2;
        const y = 24 + i * 45;
        return (
          <g key={i}>
            <Arrow
              x1={200}
              y1={69 + (i - 1) * 12}
              x2={234}
              y2={y}
              tone={dead ? "bad" : "ok"}
              dashed={dead}
            />
            <Box
              x={236}
              y={y - 15}
              w={76}
              h={30}
              tone={dead ? "bad" : "ok"}
              dashed={dead}
              label={dead ? d("dead") : `${d("server")} ${i + 1}`}
            />
          </g>
        );
      })}
      <L x={160} y={148} size={10}>
        {d("note")}
      </L>
      <L x={160} y={166} size={10} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** TLS 인증서: 올린 인증서를 로드 밸런서의 HTTPS 리스너에 붙인다. 바깥은 HTTPS, 대상에게는 푼 것 */
function TlsCertificate() {
  const d = useD("tlsCertificate");
  return (
    <Frame id="tlsCertificate" h={236}>
      <Box x={6} y={24} w={66} h={36} tone="muted" label={d("client")} />
      <Arrow x1={74} y1={42} x2={114} y2={42} tone="ok" label="HTTPS" />
      <Box x={116} y={16} w={94} h={52} tone="warn" />
      <L x={163} y={33} size={10.5}>
        {d("lb")}
      </L>
      <L x={163} y={51} size={10}>
        {d("listener")}
      </L>
      <Arrow x1={212} y1={36} x2={248} y2={25} />
      <Arrow x1={212} y1={48} x2={248} y2={59} />
      <L x={232} y={42.5} size={10} tone="muted">
        HTTP
      </L>
      <Box x={250} y={11} w={64} h={28} tone="ok" label={`${d("server")} 1`} />
      <Box x={250} y={45} w={64} h={28} tone="ok" label={`${d("server")} 2`} />
      <Arrow x1={163} y1={106} x2={163} y2={71} tone="brand" />
      <Step x={178} y={89} n={2} />
      <L x={191} y={89} anchor="start" size={10}>
        {d("attach")}
      </L>
      <Box x={95} y={108} w={136} h={42} tone="brand" />
      <L x={163} y={121} size={10.5} bold>
        {d("cert")}
      </L>
      <L x={163} y={138} size={10}>
        {d("pair")}
      </L>
      <Step x={16} y={129} n={1} />
      <L x={29} y={129} anchor="start" size={10}>
        {d("upload")}
      </L>
      <Arrow x1={67} y1={129} x2={93} y2={129} tone="brand" />
      <Note y={162} plain>
        {d("note")}
      </Note>
      <Note y={198}>{d("note2")}</Note>
    </Frame>
  );
}

/** 포트 미러링: 원본 NIC의 패킷을 복사해 센서 VM이나 외부 수집기로. 원본 통신은 그대로 */
function PortMirror() {
  const d = useD("portMirror");
  return (
    <Frame id="portMirror" h={210}>
      <Box x={6} y={20} w={70} h={36} tone="brand" label={d("source")} />
      <Box x={76} y={28} w={34} h={20} label="NIC" />
      <Arrow x1={170} y1={38} x2={113} y2={38} tone="ok" />
      <Arrow x1={170} y1={38} x2={238} y2={38} tone="ok" />
      <L x={175} y={27} size={10} tone="ok">
        {d("original")}
      </L>
      <Box x={240} y={20} w={74} h={36} tone="muted" label={d("network")} />
      <Arrow x1={93} y1={50} x2={78} y2={98} tone="brand" dashed />
      <Arrow x1={93} y1={50} x2={236} y2={98} tone="brand" dashed />
      <L x={118} y={82} size={10} tone="brand">
        {d("copy")}
      </L>
      <Box x={10} y={100} w={132} h={42} tone="ok" />
      <L x={76} y={113} size={10.5} bold>
        {d("sensor")}
      </L>
      <L x={76} y={130} size={10}>
        {d("sensorUse")}
      </L>
      <L x={160} y={121} size={10} tone="muted">
        {d("or")}
      </L>
      <Box x={178} y={100} w={132} h={42} tone="warn" />
      <L x={244} y={113} size={10.5} bold>
        {d("collector")}
      </L>
      <L x={244} y={130} size={10}>
        ERSPAN · GRE
      </L>
      <Note y={154} plain>
        {d("note")}
      </Note>
      <Note y={184}>{d("note2")}</Note>
    </Frame>
  );
}

/** 보안 그룹: 들어오는 규칙(허용·막음), 나가는 것 */
function SecurityGroup() {
  const d = useD("securityGroup");
  return (
    <Frame id="securityGroup" h={160}>
      <Box x={130} y={40} w={70} h={70} tone="brand" label={d("vm")} labelY={60} />
      <rect
        x={122}
        y={32}
        width={86}
        height={86}
        rx={10}
        fill="none"
        stroke="var(--warning)"
        strokeWidth={2}
        strokeDasharray="6 3"
      />
      <L x={165} y={24} size={10} tone="warn">
        {d("group")}
      </L>
      <Arrow x1={10} y1={58} x2={120} y2={58} tone="ok" label={d("allowed")} />
      <Arrow x1={10} y1={96} x2={70} y2={96} tone="bad" label={d("blocked")} />
      <L x={84} y={96} size={14} tone="bad" bold>
        ✕
      </L>
      <Arrow x1={210} y1={75} x2={310} y2={75} tone="muted" label={d("outbound")} />
      <L x={160} y={136} size={10}>
        {d("note")}
      </L>
      <L x={160} y={152} size={10} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** 배치 규칙: 함께(같은 노드) / 떨어져(다른 노드) */
function Placement() {
  const d = useD("placement");
  return (
    <Frame id="placement" h={168}>
      <L x={80} y={14} size={10.5} bold>
        {d("together")}
      </L>
      <Box x={20} y={28} w={120} h={60} label={d("node")} labelY={76} />
      <Vm x={36} y={40} label="app" />
      <Vm x={86} y={40} label="db" />
      <L x={80} y={104} size={10} tone="muted">
        {d("togetherNote")}
      </L>
      <L x={240} y={14} size={10.5} bold>
        {d("apart")}
      </L>
      <Box x={180} y={28} w={58} h={60} label={`${d("node")} 1`} labelY={76} />
      <Box x={244} y={28} w={58} h={60} label={`${d("node")} 2`} labelY={76} />
      <Vm x={192} y={40} label="web1" />
      <Vm x={256} y={40} label="web2" />
      <L x={240} y={104} size={10} tone="muted">
        {d("apartNote")}
      </L>
      <Note y={122} plain>
        {d("note")}
      </Note>
    </Frame>
  );
}

/** 공유 스토리지와 로컬 스토리지 — 마이그레이션 영향 */
function StorageSharing() {
  const d = useD("storageSharing");
  return (
    <Frame id="storageSharing" h={184}>
      <L x={80} y={12} size={10.5} bold>
        {d("local")}
      </L>
      <Box x={10} y={24} w={60} h={40} label={`${d("node")} A`} />
      <Box x={90} y={24} w={60} h={40} label={`${d("node")} B`} />
      <Box x={14} y={80} w={52} h={24} tone="muted" label={d("disk")} />
      <Box x={94} y={80} w={52} h={24} tone="muted" label={d("disk")} />
      <line x1={40} y1={64} x2={40} y2={80} stroke="var(--muted-foreground)" />
      <line x1={120} y1={64} x2={120} y2={80} stroke="var(--muted-foreground)" />
      <Arrow x1={68} y1={92} x2={92} y2={92} tone="warn" />
      <L x={80} y={122} size={10} tone="warn">
        {d("localMove")}
      </L>
      <L x={240} y={12} size={10.5} bold>
        {d("shared")}
      </L>
      <Box x={170} y={24} w={60} h={40} label={`${d("node")} A`} />
      <Box x={250} y={24} w={60} h={40} label={`${d("node")} B`} />
      <Box x={190} y={80} w={100} h={24} tone="brand" label={d("sharedDisk")} />
      <line x1={200} y1={64} x2={220} y2={80} stroke="var(--brand)" />
      <line x1={280} y1={64} x2={260} y2={80} stroke="var(--brand)" />
      <Arrow x1={232} y1={44} x2={248} y2={44} tone="ok" />
      <L x={240} y={122} size={10} tone="ok">
        {d("sharedMove")}
      </L>
      <Note y={138}>{d("note")}</Note>
    </Frame>
  );
}

/** 씬 프로비전·오버커밋: 약속한 크기 > 실제 디스크 */
function ThinOvercommit() {
  const d = useD("thinOvercommit");
  const vms = [
    { promised: 60, used: 22 },
    { promised: 60, used: 30 },
    { promised: 60, used: 12 },
  ];
  // 1 GiB = 1.5px, 실제 디스크 100 GiB = 150px
  return (
    <Frame id="thinOvercommit" h={164}>
      <L x={10} y={14} anchor="start" size={10.5} bold>
        {d("promised")}
      </L>
      {vms.map((vm, i) => (
        <g key={i}>
          <rect
            x={10 + i * 92}
            y={24}
            width={vm.promised * 1.5}
            height={18}
            rx={3}
            fill="none"
            stroke="var(--muted-foreground)"
            strokeDasharray="4 3"
          />
          <rect
            x={10 + i * 92}
            y={24}
            width={vm.used * 1.5}
            height={18}
            rx={3}
            fill="var(--brand)"
            opacity={0.7}
          />
          <L x={10 + i * 92 + 45} y={52} size={9.5} tone="muted">
            {`VM ${i + 1}: 60 GiB`}
          </L>
        </g>
      ))}
      <L x={10} y={78} anchor="start" size={10.5} bold>
        {d("actual")}
      </L>
      <rect
        x={10}
        y={88}
        width={150}
        height={18}
        rx={3}
        fill="var(--muted)"
        stroke="var(--muted-foreground)"
      />
      <rect x={10} y={88} width={64 * 1.5} height={18} rx={3} fill="var(--brand)" opacity={0.7} />
      <L x={170} y={97} anchor="start" size={10}>
        {d("actualNote")}
      </L>
      <Note y={118} plain>
        {d("note")}
        <span className="block" style={{ color: STROKE.warn }}>
          {d("warn")}
        </span>
      </Note>
    </Frame>
  );
}

/** 라이브 마이그레이션: 켠 채로 메모리를 옮긴다 */
function LiveMigration() {
  const d = useD("liveMigration");
  return (
    <Frame id="liveMigration" h={160}>
      <Box x={10} y={20} w={90} h={64} label={`${d("node")} A`} labelY={34} />
      <Vm x={38} y={52} />
      <Box x={220} y={20} w={90} h={64} label={`${d("node")} B`} labelY={34} />
      <Vm x={248} y={52} tone="ok" />
      <Arrow x1={102} y1={52} x2={218} y2={52} tone="brand" label={d("copy")} />
      <Arrow
        x1={102}
        y1={72}
        x2={218}
        y2={72}
        tone="brand"
        dashed
        label={d("delta")}
        labelDy={10}
      />
      <Step x={20} y={106} n={1} />
      <L x={32} y={106} anchor="start" size={10}>
        {d("step1")}
      </L>
      <Step x={20} y={126} n={2} />
      <L x={32} y={126} anchor="start" size={10}>
        {d("step2")}
      </L>
      <Step x={20} y={146} n={3} />
      <L x={32} y={146} anchor="start" size={10}>
        {d("step3")}
      </L>
    </Frame>
  );
}

/** 코드로 관리(선언 적용): 파일 → 차이 → 적용 */
function DeclarativeApply() {
  const d = useD("declarativeApply");
  // ① 파일 → ② 차이 보기 → ③ 적용 → ④ 드리프트 감시(화면에서 바꾸면 "파일과 달라짐"으로 되돌아 알림)
  return (
    <Frame id="declarativeApply" h={170}>
      <Step x={14} y={14} n={1} />
      <Box x={8} y={28} w={70} h={58} tone="muted" label={d("file")} labelY={44} />
      <L x={43} y={66} size={9.5} tone="muted">
        vms.yaml
      </L>
      <Arrow x1={80} y1={57} x2={100} y2={57} />
      <Step x={108} y={14} n={2} />
      <Box x={102} y={28} w={92} h={58} tone="brand" label={d("diff")} labelY={40} />
      <L x={112} y={54} anchor="start" size={9.5} tone="ok">
        {`+ ${d("add")}`}
      </L>
      <L x={112} y={66} anchor="start" size={9.5} tone="warn">
        {`~ ${d("change")}`}
      </L>
      <L x={112} y={78} anchor="start" size={9.5} tone="bad">
        {`− ${d("remove")}`}
      </L>
      <Step x={210} y={40} n={3} />
      <Arrow x1={196} y1={57} x2={226} y2={57} tone="ok" />
      <L x={211} y={72} size={9.5} tone="ok">
        {d("apply")}
      </L>
      <Box x={228} y={28} w={84} h={58} tone="ok" label={d("cluster")} />
      <polyline
        points="270,88 270,104 43,104"
        fill="none"
        stroke={STROKE.warn}
        strokeWidth={1.5}
        strokeDasharray="4 3"
      />
      <Arrow x1={43} y1={104} x2={43} y2={90} tone="warn" dashed />
      <Step x={30} y={120} n={4} />
      <L x={44} y={120} anchor="start" size={10} tone="warn">
        {d("watch")}
      </L>
      <L x={160} y={142} size={9.5}>
        {d("note")}
      </L>
      <L x={160} y={158} size={9.5} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** 백업 저장소: 같은 조각은 한 번만 */
function DedupStore() {
  const d = useD("dedupStore");
  // 백업마다 조각 색(같은 색 = 같은 내용)
  const backups = [
    ["brand", "ok", "warn"],
    ["brand", "ok", "bad"],
    ["brand", "ok", "warn"],
  ] as const;
  const unique = ["brand", "ok", "warn", "bad"] as const;
  return (
    <Frame id="dedupStore" h={150}>
      {backups.map((chunks, i) => (
        <g key={i}>
          <L x={10} y={26 + i * 30} anchor="start" size={10}>
            {`${d("backup")} ${i + 1}`}
          </L>
          {chunks.map((tone, j) => (
            <rect
              key={j}
              x={70 + j * 18}
              y={18 + i * 30}
              width={14}
              height={16}
              rx={2}
              fill={STROKE[tone]}
              opacity={0.75}
            />
          ))}
        </g>
      ))}
      <Arrow x1={128} y1={56} x2={204} y2={56} label={d("dedup")} />
      <Box x={208} y={20} w={102} h={72} tone="plain" label={d("store")} labelY={34} />
      {unique.map((tone, j) => (
        <rect
          key={j}
          x={218 + j * 22}
          y={52}
          width={16}
          height={18}
          rx={2}
          fill={STROKE[tone]}
          opacity={0.75}
        />
      ))}
      <L x={160} y={116} size={10}>
        {d("note")}
      </L>
      <L x={160} y={134} size={10} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** 클러스터 투표(과반): 노드 셋 중 둘이 살아야 운영 */
function Quorum() {
  const d = useD("quorum");
  const nodes: { x: number; tone: Tone; label: string }[] = [
    { x: 60, tone: "ok", label: d("vote") },
    { x: 160, tone: "ok", label: d("vote") },
    { x: 260, tone: "bad", label: d("down") },
  ];
  return (
    <Frame id="quorum" h={150}>
      {nodes.map((n, i) => (
        <g key={i}>
          <circle
            cx={n.x}
            cy={50}
            r={26}
            fill={FILL[n.tone]}
            stroke={STROKE[n.tone]}
            strokeWidth={1.5}
          />
          <L x={n.x} y={44} size={10.5}>
            {`${d("node")} ${i + 1}`}
          </L>
          <L x={n.x} y={58} size={9.5} tone={n.tone}>
            {n.label}
          </L>
        </g>
      ))}
      <L x={160} y={98} size={10.5} tone="ok" bold>
        {d("majority")}
      </L>
      <L x={160} y={118} size={10}>
        {d("note")}
      </L>
      <L x={160} y={136} size={10} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** 랜섬웨어 대비(계획 78): 위협 셋과 막는 것 */
function Ransomware() {
  const d = useD("ransomware");
  const rows = [1, 2, 3];
  return (
    <Frame id="ransomware" h={190}>
      {rows.map((n, i) => (
        <g key={n}>
          <Box x={6} y={10 + i * 46} w={124} h={32} tone="bad" label={d(`threat${n}`)} />
          <Arrow x1={132} y1={26 + i * 46} x2={150} y2={26 + i * 46} tone="ok" />
          <Box x={152} y={10 + i * 46} w={162} h={32} tone="ok" label={d(`guard${n}`)} />
        </g>
      ))}
      <L x={160} y={160} size={10}>
        {d("note")}
      </L>
      <L x={160} y={176} size={10} tone="muted">
        {d("note2")}
      </L>
    </Frame>
  );
}

/** 백업의 보호 상태(사용자 2026-12-31): 갑자기 많이 바뀐 백업은 랜섬웨어 의심, 그 앞의 정상 백업은 자동 잠금 */
function BackupGuard() {
  const d = useD("backupGuard");
  const bars = [
    { change: 3, h: 6 },
    { change: 2, h: 5 },
    { change: 3, h: 6, mark: "locked" },
    { change: 62, h: 62, mark: "suspicious" },
  ];
  return (
    <Frame id="backupGuard" h={180}>
      <L x={10} y={12} anchor="start" size={10} tone="muted">
        {d("changed")}
      </L>
      {bars.map(({ change, h, mark }, i) => {
        const x = 14 + i * 76;
        const bad = mark === "suspicious";
        return (
          <g key={i}>
            <rect x={x} y={88 - h} width={64} height={h} rx={3} fill={STROKE[bad ? "bad" : "ok"]} />
            <L x={x + 32} y={78 - h} size={10.5} bold tone={bad ? "bad" : undefined}>
              {`${change}%`}
            </L>
            <Box x={x} y={96} w={64} h={24} tone={bad ? "bad" : "ok"} label={d(`backup${i + 1}`)} />
            {mark && (
              <L x={x + 32} y={133} size={10} bold tone={bad ? "bad" : "brand"}>
                {d(mark)}
              </L>
            )}
          </g>
        );
      })}
      <Arrow x1={176} y1={44} x2={236} y2={44} tone="bad" label={d("attack")} labelDy={-12} />
      <Note y={146} plain>
        {d("note")}
      </Note>
    </Frame>
  );
}

const DIAGRAMS: Record<Exclude<DiagramId, FlowId>, () => React.ReactNode> = {
  haFencing: HaFencing,
  haCheck: HaCheck,
  backupChain: BackupChain,
  replicationDr: ReplicationDr,
  sdn: Sdn,
  router: Router,
  floatingIp: FloatingIp,
  loadBalancer: LoadBalancer,
  tlsCertificate: TlsCertificate,
  portMirror: PortMirror,
  securityGroup: SecurityGroup,
  placement: Placement,
  storageSharing: StorageSharing,
  thinOvercommit: ThinOvercommit,
  liveMigration: LiveMigration,
  declarativeApply: DeclarativeApply,
  dedupStore: DedupStore,
  quorum: Quorum,
  ransomware: Ransomware,
  backupGuard: BackupGuard,
};

export default function Diagram({ id }: { id: DiagramId }) {
  if (id in FLOWS) {
    return <FlowDiagram id={id as FlowId} />;
  }
  const Shown = DIAGRAMS[id as Exclude<DiagramId, FlowId>];
  return <Shown />;
}
