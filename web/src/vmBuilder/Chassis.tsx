// VM 구성도(VM 만들기 가운데 — 눌러서 고르는 구조): VM 전체가 칸으로 한눈에 있다. 왼쪽은 CPU·메모리와 VM 본체(머리 줄 —
// 이름·시작점·OS 고르기, 디스크(위가 먼저 부팅)·CD 드라이브·부팅 순서), 오른쪽은 배치·NIC·첫 부팅·보호·펌웨어. 칸이나 그
// 줄을 누르면 그 자리에 고르기 창(`Picker` — 넓은 화면 팝오버, 휴대폰 아래 서랍)이 열려 예전 부품 상자에 있던 것을 고른다.
// 고르면 창이 닫히고 바뀐 칸이 잠깐 밝아진다. 칸은 지금 값이나 분명한 빈 상태("디스크 추가")를 보이고, 문제는 그 칸에(오류
// 빨강·경고 노랑 — 아이콘과 글도) 붙는다. 디스크·CD·NIC 줄의 `⋮`는 위로·아래로·빼기(부팅 순서 바꾸기)다.
import {
  ChevronRight,
  CircleX,
  Cpu,
  Disc,
  EllipsisVertical,
  HardDrive,
  MapPin,
  MemoryStick,
  Network,
  Pencil,
  Plus,
  Rocket,
  ShieldCheck,
  ShieldPlus,
  TriangleAlert,
} from "lucide-react";
import { type ComponentProps, forwardRef, type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { InfoButton } from "@/components/InfoButton";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { formatMib } from "@/lib/format";
import { cn } from "@/lib/utils";
import { bootList } from "@/vms/boot";
import { useBuilder } from "@/vmBuilder/context";
import { Settings } from "@/vmBuilder/Inspector";
import { blockLabel, problemSlot, problemText, slotLabel, type Thing } from "@/vmBuilder/labels";
import { accepts } from "@/vmBuilder/model/accepts";
import { memoryFit } from "@/vmBuilder/model/parts";
import { needsOs, type Problem } from "@/vmBuilder/model/problems";
import type { Block, ListKind } from "@/vmBuilder/model/slots";
import { formOnly } from "@/vmBuilder/model/state";
import { OsPicker } from "@/vmBuilder/OsPicker";
import { Picker } from "@/vmBuilder/Picker";
import {
  CdromPicker,
  CloudInitPicker,
  ComputePicker,
  DiskPicker,
  DisksPicker,
  NicPicker,
  NicsPicker,
  PlacementPicker,
  ProtectionPicker,
} from "@/vmBuilder/Pickers";
import { MAX_CDROMS, MAX_NICS } from "@/vms/form";

const level = (list: readonly Problem[]) =>
  list.some((p) => p.level === "error") ? "error" : list.length > 0 ? "warn" : undefined;

/** 칸의 상태 속성: 문제 수준, 고르기 창이 열림(그 칸이나 그 줄), 방금 바뀜 */
function useMarks(id: string, own: readonly Problem[]) {
  const b = useBuilder();
  const sel = b.selected;
  return {
    "data-vb": id,
    "data-level": level(own),
    "data-open": sel === id || sel?.startsWith(`${id}.`) ? "" : undefined,
    "data-flash": b.flashing === id ? "" : undefined,
  };
}

/** 칸 하나: 제목(아이콘·ⓘ·제목 줄 단추), 내용, 그 칸의 문제 */
export function Panel({
  id,
  icon,
  info,
  action,
  children,
  quiet = false,
  className,
}: {
  id: string;
  icon?: ReactNode;
  /** 제목 옆 ⓘ(도움말 주제와 한 줄 설명) */
  info?: { topic: string; line: string };
  /** 제목 줄 끝의 단추(고치기) */
  action?: ReactNode;
  children?: ReactNode;
  /** 제목을 화면 읽기에만(VM 본체 — 머리 줄이 이름을 보임) */
  quiet?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  const b = useBuilder();
  const label = slotLabel(t, id, b.s);
  const own = b.list.filter((p) => problemSlot(p.at) === id);
  const marks = useMarks(id, own);
  return (
    <div
      role="group"
      aria-label={
        own.length ? t("vmBuilder.slot.problems", { name: label, count: own.length }) : label
      }
      {...marks}
      className={cn("vb-panel", className)}
    >
      <div className={cn("flex min-h-7 items-center gap-1.5", quiet && "sr-only")}>
        <h3
          id={`vb-${id}`}
          tabIndex={-1}
          className="flex min-w-0 items-center gap-1.5 text-xs font-semibold tracking-wide text-muted-foreground uppercase outline-none"
        >
          {icon}
          <span className="truncate">{label}</span>
        </h3>
        {info && <InfoButton topic={info.topic} label={label} line={info.line} />}
        <span className="ml-auto flex shrink-0 items-center">{action}</span>
      </div>
      {children}
      <Problems list={own} />
    </div>
  );
}

/** 이보다 긴 문제 글(서버의 원문 오류 등)은 두 줄로 줄이고 "자세히"로 펼친다(그림이 넘치지 않게). */
const LONG = 110;

function Problems({ list }: { list: readonly Problem[] }) {
  return list.map((p, i) => <ProblemLine key={i} p={p} />);
}

function ProblemLine({ p }: { p: Problem }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const text = problemText(t, p);
  const long = text.length > LONG;
  return (
    <p className="vb-problem" data-level={p.level}>
      {p.level === "error" ? (
        <CircleX aria-hidden className="mt-px size-3.5 shrink-0" />
      ) : (
        <TriangleAlert aria-hidden className="mt-px size-3.5 shrink-0" />
      )}
      <span className="min-w-0 break-words">
        <span className="sr-only">{t(`vmBuilder.check.${p.level}`)}: </span>
        <span className={cn(long && !open && "vb-clamp")}>{text}</span>
        {long && (
          <button
            type="button"
            aria-expanded={open}
            className="underline"
            onClick={() => setOpen(!open)}
          >
            {open ? t("vmBuilder.check.less") : t("vmBuilder.check.detail")}
          </button>
        )}
      </span>
    </p>
  );
}

/** 칸의 값 단추(누르면 고르기 창): 지금 값을 크게, 끝에 › */
const ValueButton = forwardRef<
  HTMLButtonElement,
  ComponentProps<"button"> & { label: string; empty?: boolean }
>(function ValueButton({ label, empty = false, children, className, ...rest }, ref) {
  const b = useBuilder();
  return (
    <button
      ref={ref}
      type="button"
      aria-label={label}
      disabled={b.busy}
      data-empty={empty ? "" : undefined}
      className={cn("vb-hit", className)}
      {...rest}
    >
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">{children}</span>
      <ChevronRight aria-hidden className="vb-chev size-4 shrink-0" />
    </button>
  );
});

/** 더하기 타일(점선 — 누르면 고르기 창). 비었을 때는 크게, 줄이 있으면 얇게 */
const AddTile = forwardRef<
  HTMLButtonElement,
  ComponentProps<"button"> & { label: string; hint?: string; disabled?: boolean }
>(function AddTile({ label, hint, disabled, className, ...rest }, ref) {
  const b = useBuilder();
  return (
    <button
      ref={ref}
      type="button"
      disabled={disabled || b.busy}
      className={cn("vb-add", hint && "vb-add-big", className)}
      {...rest}
    >
      <Plus aria-hidden className="size-4 shrink-0" />
      <span className="flex min-w-0 flex-col text-left">
        <span className="font-medium">{label}</span>
        {hint && <span className="text-xs font-normal text-muted-foreground">{hint}</span>}
      </span>
    </button>
  );
});

const CORES = [1, 2, 4, 8, 16];
const MEMORY_GIB = [1, 2, 4, 8, 16, 32];

/** 눌러 고르는 값 칩 줄(지금 값은 눌린 칩) */
function Chips({
  label,
  values,
  current,
  unit,
  onPick,
}: {
  label: string;
  values: number[];
  current: number;
  unit: (n: number) => string;
  onPick(n: number): void;
}) {
  const b = useBuilder();
  return (
    <div role="group" aria-label={label} className="flex flex-wrap gap-1">
      {values.map((n) => (
        <button
          key={n}
          type="button"
          aria-pressed={n === current}
          aria-label={`${label} ${unit(n)}`}
          disabled={b.busy}
          onClick={() => onPick(n)}
          className="vb-chip"
        >
          {n}
        </button>
      ))}
    </div>
  );
}

/** CPU·메모리: 칩으로 바로 고름, 연필은 크기 프리셋·밀대·CPU 모델 창 */
function Compute() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const vcpus = v.sockets * (Number(v.cores) || 0);
  const mib = Number(v.memory) || 0;
  const fit = memoryFit(b.ctx, v.node, mib);
  const label = slotLabel(t, "compute", b.s);
  const set = (patch: Partial<typeof v>) => b.record({ ...b.s, values: { ...v, ...patch } });
  return (
    <Panel
      id="compute"
      className="vb-span"
      icon={<Cpu aria-hidden className="size-3.5" />}
      action={
        <Picker
          id="compute"
          title={label}
          trigger={
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              disabled={b.busy}
              aria-label={t("vmBuilder.page.inspectSlot", { slot: label })}
              title={t("vmBuilder.page.inspectSlot", { slot: label })}
            >
              <Pencil />
            </Button>
          }
        >
          <ComputePicker />
        </Picker>
      }
    >
      <p className="sr-only">
        {t("vmBuilder.page.compute", { vcpus, memory: formatMib(mib), model: v.model })}
      </p>
      <div className="vb-compute">
        <div className="flex flex-col gap-1.5">
          <span className="flex items-baseline gap-1.5 text-xs text-muted-foreground">
            {t("vmBuilder.pic.cores")}
            <span className="vb-big">{vcpus}</span>
          </span>
          <Chips
            label={t("vmBuilder.pic.cores")}
            values={CORES}
            current={v.sockets === 1 ? Number(v.cores) : 0}
            unit={(n) => t("vmBuilder.pic.vcpu", { count: n })}
            onPick={(n) => set({ sockets: 1, cores: String(n) })}
          />
          <span className="truncate text-xs text-muted-foreground">
            {t("vmBuilder.check.cpu", { model: v.model })}
          </span>
        </div>
        <div className="flex flex-col gap-1.5">
          <span className="flex items-baseline gap-1.5 text-xs text-muted-foreground">
            <MemoryStick aria-hidden className="size-3.5 self-center" />
            {t("vmBuilder.pic.memory")}
            <span className="vb-big">{formatMib(mib)}</span>
          </span>
          <Chips
            label={t("vmBuilder.pic.memory")}
            values={MEMORY_GIB}
            current={mib % 1024 === 0 ? mib / 1024 : 0}
            unit={(n) => `${n} GiB`}
            onPick={(n) => set({ memory: String(n * 1024) })}
          />
          {fit && (
            <span
              className="text-xs text-muted-foreground"
              data-level={fit === "over" ? "warn" : undefined}
            >
              {t(`vmBuilder.pic.fit.${fit}`)}
            </span>
          )}
        </div>
      </div>
    </Panel>
  );
}

/** VM 본체의 머리 줄: 이름, 시작점, OS 고르기(디스크가 비었을 때), 템플릿 바탕 고치기 */
function Head() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const base = b.s.base;
  const template = base.kind === "template";
  const os = needsOs(b.s) || b.selected === "os";
  return (
    <div className="vb-head">
      <span aria-hidden className="flex gap-1">
        <span className="vb-led" style={{ background: "var(--success)" }} />
        <span className="vb-led" />
        <span className="vb-led" />
      </span>
      <span className="flex min-w-0 flex-1 basis-32 flex-col">
        <span className="truncate text-sm font-semibold">
          {v.name || t("vmBuilder.pic.unnamed")}
        </span>
        <span className="truncate text-xs text-muted-foreground">
          {template
            ? t("vmBuilder.page.baseTemplate", {
                name: b.ctx.vms.find((x) => x.id === base.id)?.name ?? "",
              })
            : t(`vmBuilder.pic.preset.${b.s.preset}`)}
        </span>
      </span>
      {os && (
        <Picker
          id="os"
          title={t("vmBuilder.os.title")}
          titleId="vb-os"
          focusTitle
          trigger={
            <Button type="button" size="sm" disabled={b.busy}>
              <Disc aria-hidden />
              {t("vmBuilder.os.open")}
            </Button>
          }
        >
          <OsPicker />
        </Picker>
      )}
      {template && (
        <Picker
          id="vm"
          title={t("vmBuilder.inspect.title", { slot: t("vmBuilder.pic.base") })}
          trigger={
            <Button type="button" variant="outline" size="sm" disabled={b.busy}>
              <Pencil aria-hidden />
              {t("vmBuilder.pic.base")}
            </Button>
          }
        >
          <Settings id="vm" />
        </Picker>
      )}
    </div>
  );
}

/** 디스크·CD·NIC 목록 칸: 줄마다 고르기 창, 끝에 더하기 타일 */
function ListPanel({
  list,
  icon,
  addLabel,
  addMax,
  className,
  footer,
}: {
  list: ListKind;
  icon: ReactNode;
  addLabel: string;
  addMax: number;
  className?: string;
  footer?: ReactNode;
}) {
  const { t } = useTranslation();
  const b = useBuilder();
  const rows = b.s.values[list];
  const template = b.s.base.kind === "template";
  // 템플릿 배포는 디스크·NIC를 더하지 못한다(CD도 — 배포 요청에 칸이 없음).
  const canAdd = !template && rows.length < addMax;
  const add = (
    <Picker
      id={list}
      title={addLabel}
      trigger={
        <AddTile
          label={addLabel}
          hint={rows.length === 0 ? t(`vmBuilder.empty.${list}`) : undefined}
          aria-label={addLabel}
        />
      }
    >
      {list === "disks" ? <DisksPicker /> : list === "nics" ? <NicsPicker /> : <CdromPicker />}
    </Picker>
  );
  return (
    <Panel id={list} icon={icon} className={className}>
      {rows.length > 0 && (
        <div className="flex flex-col gap-1.5">
          {rows.map((_, index) => (
            <Row key={index} list={list} index={index} />
          ))}
        </div>
      )}
      {canAdd
        ? add
        : rows.length === 0 && (
            <p className="text-xs text-muted-foreground">
              {template ? t("vmBuilder.reason.templateFixed") : t(`vmBuilder.empty.${list}`)}
            </p>
          )}
      {footer}
    </Panel>
  );
}

/** 디스크·CD·NIC 한 줄: 누르면 그 줄의 고르기 창, `⋮`은 위로·아래로·빼기 */
function Row({ list, index }: { list: ListKind; index: number }) {
  const { t } = useTranslation();
  const b = useBuilder();
  const block: Block = { kind: "block", id: `block:${list}.${index}`, list, index };
  const label = blockLabel(t, block, b.s);
  const thing: Thing = { ...block, label };
  const id = `${list}.${index}`;
  const own = b.list.filter((p) => problemSlot(p.at) === id);
  const marks = useMarks(id, own);
  const v = b.s.values;
  const boot = bootList(
    v.disks.map((d) => (d.bootOrder ? Number(d.bootOrder) : null)),
    v.cdroms.map((c) => (c.bootOrder ? Number(c.bootOrder) : null)),
  );
  const kind = list === "disks" ? "disk" : list === "cdroms" ? "cdrom" : null;
  const bootAt = kind ? boot.booting.findIndex((d) => d.kind === kind && d.index === index) : -1;
  const summary = (() => {
    if (list === "disks") {
      const d = v.disks[index]!;
      return [
        d.kind === "new" ? `${d.sizeGib} GiB · ${d.pool}` : d.sizeGib && `→ ${d.sizeGib} GiB`,
        d.bus,
      ]
        .filter(Boolean)
        .join(" · ");
    }
    if (list === "cdroms") {
      const c = v.cdroms[index]!;
      return [
        c.iso || t("vmBuilder.page.emptyDrive"),
        c.bootOrder === "1" && t("vmBuilder.page.bootFirst"),
      ]
        .filter(Boolean)
        .join(" · ");
    }
    const n = v.nics[index]!;
    const net = v.cloudInit.enabled ? v.cloudInit.networks[index] : undefined;
    return [
      n.model,
      n.ips,
      net &&
        (net.ipv4 === "static"
          ? net.ipv4Address || t("vmBuilder.part.addr.static")
          : t("vmBuilder.part.addr.dhcp")),
    ]
      .filter(Boolean)
      .join(" · ");
  })();
  const name =
    list === "disks"
      ? v.disks[index]!.volume || t("vmBuilder.pic.noVolume")
      : list === "cdroms"
        ? t("vmBuilder.pic.boot.cdrom", { n: index + 1 })
        : v.nics[index]!.network;
  const move = (to: string) => {
    const said = b.put(thing, to);
    b.announce(said ?? t("vmBuilder.pick.moved", { item: label, slot: slotLabel(t, to, b.s) }));
  };
  const can = (to: string) => accepts(thing, to, b.s, b.ctx).ok;
  const up = `${list}.${index - 1}`;
  const down = `${list}.${index + 1}`;
  return (
    <div role="group" aria-label={label} {...marks} className="vb-row">
      <div className="flex items-stretch gap-1">
        <Picker
          id={id}
          title={label}
          trigger={
            <ValueButton label={`${label} ${summary}`} data-block={id} className="vb-hit-row">
              <span className="flex min-w-0 items-center gap-1.5">
                {bootAt !== -1 && (
                  <span
                    className="vb-boot"
                    title={t("vmBuilder.pic.bootN", { n: bootAt + 1 })}
                    aria-hidden
                  >
                    {bootAt + 1}
                  </span>
                )}
                <span className="truncate text-sm font-medium">{name}</span>
              </span>
              <span className="flex min-w-0 flex-wrap items-center gap-1 text-xs text-muted-foreground">
                <span className="truncate">{summary}</span>
                {list === "nics" &&
                  v.nics[index]!.securityGroups.map((g) => (
                    <span key={g} className="vb-tag">
                      {g}
                    </span>
                  ))}
              </span>
            </ValueButton>
          }
        >
          {list === "disks" ? (
            <DiskPicker index={index} />
          ) : list === "cdroms" ? (
            <CdromPicker index={index} />
          ) : (
            <NicPicker index={index} />
          )}
        </Picker>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="self-center"
              disabled={b.busy}
              aria-label={t("vmBuilder.page.actions", { name: label })}
            >
              <EllipsisVertical />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem disabled={!can(up)} onSelect={() => move(up)}>
              {t("vmBuilder.page.moveUp")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={!can(down)} onSelect={() => move(down)}>
              {t("vmBuilder.page.moveDown")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={!can("trash")} onSelect={() => move("trash")}>
              {t("vmBuilder.page.remove")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      <Problems list={own} />
    </div>
  );
}

/** 값 하나인 칸(배치·첫 부팅·보호): 칸 전체가 고르기 창 단추 */
function ValuePanel({
  id,
  icon,
  info,
  value,
  sub,
  empty,
  wide,
  children,
}: {
  id: string;
  icon: ReactNode;
  info?: { topic: string; line: string };
  value: string;
  sub?: string;
  empty: boolean;
  wide?: boolean;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const b = useBuilder();
  const label = slotLabel(t, id, b.s);
  return (
    <Panel id={id} icon={icon} info={info}>
      <Picker
        id={id}
        title={label}
        wide={wide}
        trigger={
          <ValueButton label={`${label}: ${value}${sub ? ` · ${sub}` : ""}`} empty={empty}>
            <span
              className={cn("truncate text-sm", empty ? "text-muted-foreground" : "font-medium")}
            >
              {value}
            </span>
            {sub && <span className="truncate text-xs text-muted-foreground">{sub}</span>}
          </ValueButton>
        }
      >
        {children}
      </Picker>
    </Panel>
  );
}

function Placement() {
  const { t } = useTranslation();
  const b = useBuilder();
  const s = b.s;
  const node = b.ctx.nodes?.find((n) => n.id === s.values.node);
  const value = s.zone
    ? t("vmBuilder.part.zone", { name: s.zone.value })
    : node
      ? node.name
      : b.ctx.nodes === null
        ? t("vmBuilder.pic.serverPicks")
        : t("vmBuilder.part.auto");
  const sub = s.zone
    ? t(s.zone.hard ? "vmBuilder.inspect.zoneHard" : "vmBuilder.inspect.zoneSoft")
    : node
      ? s.values.pinned
        ? t("vmBuilder.pic.pinned")
        : undefined
      : t("vmBuilder.pic.autoText");
  return (
    <ValuePanel
      id="placement"
      icon={<MapPin aria-hidden className="size-3.5" />}
      info={{ topic: "vmForm.placement", line: t("vmBuilder.slotInfo.placement") }}
      value={value}
      sub={sub}
      empty={false}
    >
      <PlacementPicker />
    </ValuePanel>
  );
}

function FirstBoot() {
  const { t } = useTranslation();
  const b = useBuilder();
  const ci = b.s.values.cloudInit;
  const value = ci.enabled
    ? [ci.user || t("vmBuilder.page.ciOn"), ci.sshKeys.trim() !== "" && t("vmBuilder.page.keys")]
        .filter(Boolean)
        .join(" · ")
    : t("vmBuilder.pic.off");
  return (
    <ValuePanel
      id="cloudInit"
      icon={<Rocket aria-hidden className="size-3.5" />}
      info={{ topic: "vmForm.cloudInit", line: t("vmBuilder.slotInfo.cloudInit") }}
      value={value}
      sub={ci.enabled ? undefined : t("vmBuilder.empty.cloudInit")}
      empty={!ci.enabled}
      wide
    >
      <CloudInitPicker />
    </ValuePanel>
  );
}

function Protection() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  return (
    <ValuePanel
      id="protection"
      icon={<ShieldPlus aria-hidden className="size-3.5" />}
      info={{ topic: "vmForm.ha", line: t("vmBuilder.slotInfo.protection") }}
      value={v.ha ? t("vmBuilder.part.ha") : t("vmBuilder.pic.off")}
      sub={v.ha ? v.haGroup || undefined : t("vmBuilder.empty.protection")}
      empty={!v.ha}
    >
      <ProtectionPicker />
    </ValuePanel>
  );
}

/** 펌웨어·보안: 누르면 고급 설정 서랍(펌웨어·보안 부팅·TPM·게스트 에이전트 칸) */
function Firmware() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const label = t("vmBuilder.pic.security");
  const value = [
    v.firmware === "uefi" ? "UEFI" : "BIOS",
    v.secureBoot && t("vmBuilder.pic.secureBoot"),
    v.tpm && "TPM",
    v.guestOs === "windows" && v.machine === "virt" && t("vmBuilder.pic.windowsArm"),
    v.guestAgent && t("vmBuilder.pic.agent"),
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <div className="vb-panel">
      <h3 className="flex items-center gap-1.5 text-xs font-semibold tracking-wide text-muted-foreground uppercase">
        <ShieldCheck aria-hidden className="size-3.5" />
        {label}
      </h3>
      <ValueButton
        label={`${label}: ${value} — ${t("vmBuilder.pic.inAdvanced")}`}
        aria-haspopup="dialog"
        onClick={() => b.openAdvanced()}
      >
        <span className="truncate text-sm font-medium">{value}</span>
        <span className="truncate text-xs text-muted-foreground">
          {t("vmBuilder.pic.inAdvanced")}
        </span>
      </ValueButton>
    </div>
  );
}

export function Chassis() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const template = b.s.base.kind === "template";
  // 그림 위 칩(설계 §8.6): 템플릿 바탕이면 놓을 때 비운 칸, 아니면 고급에서 고친 칸
  const carried = template ? (b.s.cleared ?? []) : formOnly(v);
  const boot = bootList(
    v.disks.map((d) => (d.bootOrder ? Number(d.bootOrder) : null)),
    v.cdroms.map((c) => (c.bootOrder ? Number(c.bootOrder) : null)),
  );
  const bootText = boot.booting
    .map((d) => t(`vmBuilder.pic.boot.${d.kind}`, { n: d.index + 1 }))
    .join(" → ");
  return (
    <section
      aria-label={t("vmBuilder.pic.title")}
      className="vb-col vb-center flex min-w-0 flex-col gap-2"
    >
      <h2 className="sr-only">{t("vmBuilder.pic.title")}</h2>
      <p className="vb-hint">{t("vmBuilder.pic.hint")}</p>
      {carried.length > 0 && (
        <p className="self-start rounded-full border bg-muted px-3 py-1 text-xs">
          {t(template ? "vmBuilder.page.formCleared" : "vmBuilder.page.formOnly", {
            count: carried.length,
            names: carried.map((k) => t(`vmBuilder.carried.${k}`)).join(", "),
          })}
        </p>
      )}
      <div className="vb-pic">
        <Compute />
        <div className="vb-stack">
          <Panel id="vm" quiet className="vb-box">
            <Head />
            <ListPanel
              list="disks"
              icon={<HardDrive aria-hidden className="size-3.5" />}
              addLabel={t("vmBuilder.pic.addDisk")}
              addMax={Infinity}
            />
            <ListPanel
              list="cdroms"
              icon={<Disc aria-hidden className="size-3.5" />}
              addLabel={t("vmBuilder.pic.addCdrom")}
              addMax={MAX_CDROMS}
            />
            {bootText && (
              <p className="px-1 text-xs text-muted-foreground">
                {t("vmBuilder.pic.bootOrder", { order: bootText })}
              </p>
            )}
          </Panel>
        </div>
        <div className="vb-stack">
          <Placement />
          <ListPanel
            list="nics"
            icon={<Network aria-hidden className="size-3.5" />}
            addLabel={t("vmBuilder.pic.addNic")}
            addMax={MAX_NICS}
          />
          <FirstBoot />
          <Protection />
          <Firmware />
        </div>
      </div>
    </section>
  );
}
