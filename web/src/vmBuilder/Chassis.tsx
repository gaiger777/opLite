// VM 구성도(VM 만들기 가운데 — 눌러서 고르는 구조): VM 전체가 칸으로 한눈에 있다. 필수 — 왼쪽은 CPU·메모리와 VM 본체(머리 줄 —
// 이름·시작점·OS 고르기, 디스크·CD 드라이브·부팅 순서), 오른쪽은 배치·NIC와 그 아래 선 너머 선택 — 첫 부팅·보호·펌웨어·GPU·암호화. 칸이나 그
// 줄을 누르면 그 자리에 고르기 창(`Picker` — 넓은 화면 팝오버, 휴대폰 아래 서랍)이 열려 예전 부품 상자에 있던 것을 고른다.
// 고르면 창이 닫히고 바뀐 칸이 잠깐 밝아진다. 칸은 지금 값이나 분명한 빈 상태("디스크 추가")를 보이고, 문제는 그 칸에(오류
// 빨강·경고 노랑 — 아이콘과 글도) 붙는다. 디스크·CD·NIC 줄의 `⋮`는 빼기, 손잡이는 목록 안 자리 옮기기다. 부팅
// 순서는 디스크·CD를 한 목록에 모은 "부팅 순서" 칸에서만 바꾼다(번호 배지는 어디서나 그 차례).
import {
  ArrowDown,
  ArrowUp,
  Cpu,
  Disc,
  EllipsisVertical,
  HardDrive,
  MapPin,
  MemoryStick,
  Network,
  Pencil,
  Plus,
  Power,
  Rocket,
  ShieldCheck,
  ShieldPlus,
  X,
} from "lucide-react";
import { type ComponentProps, forwardRef, lazy, type ReactNode, Suspense } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  AddTile as Add,
  Panel as Card,
  PanelGroup,
  Problems,
  ValueButton as Value,
} from "@/composer/Panel";
import { worst } from "@/composer/problems";
import { hasGpus } from "@/gpu/use/gate";
import { formatMib } from "@/lib/format";
import { cn } from "@/lib/utils";
import { type BootDevice, bootList, orderBoot } from "@/vms/boot";
import type { VmFormValues } from "@/vms/form";
import { useBuilder } from "@/vmBuilder/context";
import { EncryptSlot } from "@/vmBuilder/EncryptSlot";
import { Settings } from "@/vmBuilder/Inspector";
import { blockLabel, problemSlot, problemText, slotLabel, type Thing } from "@/vmBuilder/labels";
import { accepts } from "@/vmBuilder/model/accepts";
import { memoryFit } from "@/vmBuilder/model/parts";
import { needsOs, type Problem } from "@/vmBuilder/model/problems";
import type { Block, ListKind } from "@/vmBuilder/model/slots";
import { formOnly } from "@/vmBuilder/model/state";
import { OsPicker } from "@/vmBuilder/OsPicker";
import { Picker } from "@/vmBuilder/Picker";
import { Grip, useReorder } from "@/vmBuilder/Reorder";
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
import { techLabel } from "@/vms/confidential";
import { MAX_CDROMS, MAX_NICS } from "@/vms/form";

// GPU 칸(계획 94-8b)은 GPU를 알린 노드가 있는 클러스터에서만 받는 늦은 조각이다 — 문구(`gpuUse.*`)도 함께 받는다.
const GpuSlot = lazy(() =>
  Promise.all([
    import("@/gpu/use/GpuSlot"),
    import("@/gpu/use/strings").then((s) => s.loadGpuUseStrings()),
  ]).then(([m]) => ({ default: m.GpuSlot })),
);

/** 칸의 상태 속성: 문제 수준, 고르기 창이 열림(그 칸이나 그 줄), 방금 바뀜(줄 — 칸은 `Panel`이 그린다) */
function useMarks(id: string, own: readonly Problem[]) {
  const b = useBuilder();
  const sel = b.selected;
  return {
    "data-vb": id,
    "data-level": worst(own),
    "data-open": sel === id || sel?.startsWith(`${id}.`) ? "" : undefined,
    "data-flash": b.flashing === id ? "" : undefined,
  };
}

/** 칸 `id`의 공통 패널 속성: 이름, 제목 id, 그 칸의 문제, 열림(그 칸이나 그 줄), 방금 바뀜 */
function usePanel(id: string) {
  const { t } = useTranslation();
  const b = useBuilder();
  const sel = b.selected;
  return {
    label: slotLabel(t, id, b.s),
    headingId: `vb-${id}`,
    problems: b.list.filter((p) => problemSlot(p.at) === id),
    text: (p: Problem) => problemText(t, p),
    open: sel === id || sel?.startsWith(`${id}.`) === true,
    flash: b.flashing === id,
    "data-vb": id,
  };
}

/** 칸 하나(공통 `composer/Panel`): 제목(아이콘·ⓘ·제목 줄 단추), 내용, 그 칸의 문제 */
function Panel({
  id,
  ...rest
}: { id: string } & Omit<ComponentProps<typeof Card>, keyof ReturnType<typeof usePanel>>) {
  return <Card {...usePanel(id)} {...rest} />;
}

/** 칸의 값 단추(누르면 고르기 창 — 보내는 중에는 못 누름) */
const ValueButton = forwardRef<HTMLButtonElement, ComponentProps<typeof Value>>(
  function ValueButton(props, ref) {
    const b = useBuilder();
    return <Value ref={ref} disabled={b.busy} {...props} />;
  },
);

/** 더하기 타일(보내는 중에는 못 누름) */
const AddTile = forwardRef<HTMLButtonElement, ComponentProps<typeof Add>>(function AddTile(
  { disabled, ...rest },
  ref,
) {
  const b = useBuilder();
  return <Add ref={ref} disabled={disabled || b.busy} {...rest} />;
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
  // 끌어서 순서 바꾸기: 옮긴 줄을 그 목록의 새 자리에 넣는다(부팅 순서는 줄을 따라간다 — 바꾸기는 "부팅 순서" 칸)
  const reorder = useReorder(rows.length, (from, to) => {
    const block: Block = { kind: "block", id: `block:${list}.${from}`, list, index: from };
    const label = blockLabel(t, block, b.s);
    const slot = `${list}.${to}`;
    const said = b.put({ ...block, label }, slot);
    b.announce(said ?? t("vmBuilder.pick.moved", { item: label, slot: slotLabel(t, slot, b.s) }));
  });
  const sortable = !template && !b.busy && rows.length > 1;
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
    <PanelGroup
      {...usePanel(list)}
      icon={icon}
      className={className}
      rows={rows.map((_, index) => (
        <Row key={index} list={list} index={index} reorder={sortable ? reorder : undefined} />
      ))}
      add={canAdd ? add : undefined}
      empty={template ? t("vmBuilder.reason.templateFixed") : t(`vmBuilder.empty.${list}`)}
      footer={footer}
    />
  );
}

/** 디스크·CD·NIC 한 줄: 누르면 그 줄의 고르기 창, `⋮`은 위로·아래로·빼기 */
function Row({
  list,
  index,
  reorder,
}: {
  list: ListKind;
  index: number;
  reorder?: ReturnType<typeof useReorder>;
}) {
  const { t } = useTranslation();
  const b = useBuilder();
  const block: Block = { kind: "block", id: `block:${list}.${index}`, list, index };
  const label = blockLabel(t, block, b.s);
  const thing: Thing = { ...block, label };
  const id = `${list}.${index}`;
  const own = b.list.filter((p) => problemSlot(p.at) === id);
  const marks = useMarks(id, own);
  const v = b.s.values;
  const boot = bootOf(v);
  const kind = list === "disks" ? "disk" : list === "cdroms" ? "cdrom" : null;
  const bootAt = kind ? boot.booting.findIndex((d) => d.kind === kind && d.index === index) : -1;
  const summary = (() => {
    if (list === "disks") {
      const d = v.disks[index]!;
      return [
        d.kind === "new" ? `${d.sizeGib} GiB · ${d.pool}` : d.sizeGib && `→ ${d.sizeGib} GiB`,
        d.bus,
        bootAt === -1 && t("vmBuilder.boot.off"),
      ]
        .filter(Boolean)
        .join(" · ");
    }
    if (list === "cdroms") {
      const c = v.cdroms[index]!;
      return c.iso || t("vmBuilder.page.emptyDrive");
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
  return (
    <div role="group" aria-label={label} {...marks} {...reorder?.row(index)} className="vb-row">
      <div className="flex items-stretch gap-1">
        {reorder && (
          <Grip label={t("vmBuilder.page.reorder", { name: label })} {...reorder.handle(index)} />
        )}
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
            <DropdownMenuItem disabled={!can("trash")} onSelect={() => move("trash")}>
              {t("vmBuilder.page.remove")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      <Problems list={own} text={(p) => problemText(t, p)} />
    </div>
  );
}

/**
 * 보이는 부팅 순서: 서버 규칙(`effectiveBoot`) 그대로이되, CD 없이 디스크에 값이 하나도 없으면 펌웨어가 디스크를
 * 차례로 읽으므로 디스크 순서로 보인다.
 */
function bootOf(v: Pick<VmFormValues, "disks" | "cdroms">): {
  booting: BootDevice[];
  off: BootDevice[];
} {
  const boot = bootList(
    v.disks.map((d) => (d.bootOrder ? Number(d.bootOrder) : null)),
    v.cdroms.map((c) => (c.bootOrder ? Number(c.bootOrder) : null)),
  );
  if (v.cdroms.length === 0 && v.disks.every((d) => d.bootOrder === "")) {
    return { booting: v.disks.map((_, index) => ({ kind: "disk" as const, index })), off: [] };
  }
  return boot;
}

/**
 * 부팅 순서 칸: 디스크와 CD를 한 목록에 부팅 차례대로(번호 1, 2, …). 손잡이로 끌거나 ↑·↓ 단추로 옮기고, 디스크는
 * 부팅에서 빼거나 다시 넣는다(CD는 늘 부팅한다 — 서버 규칙). 바꾸면 모든 장치에 순번을 적는다.
 */
function BootPanel() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const { booting, off } = bootOf(v);
  const template = b.s.base.kind === "template";
  const fixed = template || b.busy;
  const nameOf = (d: BootDevice) => {
    const label = t(`vmBuilder.pic.boot.${d.kind}`, { n: d.index + 1 });
    const what =
      d.kind === "disk"
        ? v.disks[d.index]!.volume || t("vmBuilder.pic.noVolume")
        : v.cdroms[d.index]!.iso || t("vmBuilder.page.emptyDrive");
    return { label, what };
  };
  const apply = (next: BootDevice[], said: string) => {
    b.record({ ...b.s, values: { ...v, ...orderBoot(v.disks, v.cdroms, next) } });
    b.announce(said);
  };
  const moveTo = (from: number, to: number) => {
    const next = [...booting];
    const [d] = next.splice(from, 1);
    next.splice(to, 0, d!);
    apply(next, t("vmBuilder.boot.moved", { name: nameOf(d!).label, n: to + 1 }));
  };
  const reorder = useReorder(booting.length, moveTo);
  if (booting.length + off.length === 0) {
    return null;
  }
  return (
    <Card
      label={t("vmBuilder.boot.title")}
      headingId="vb-boot-order"
      icon={<Power aria-hidden className="size-3.5" />}
      problems={[]}
      text={(p) => problemText(t, p)}
    >
      <ol className="flex flex-col gap-1" aria-label={t("vmBuilder.boot.title")}>
        {booting.map((d, i) => {
          const { label, what } = nameOf(d);
          const Icon = d.kind === "disk" ? HardDrive : Disc;
          return (
            <li
              key={`${d.kind}${d.index}`}
              {...(fixed ? {} : reorder.row(i))}
              className="vb-row vb-boot-row gap-1 rounded-md border bg-background px-1 py-1"
            >
              {!fixed && booting.length > 1 && (
                <Grip label={t("vmBuilder.page.reorder", { name: label })} {...reorder.handle(i)} />
              )}
              <span className="vb-boot" aria-hidden>
                {i + 1}
              </span>
              <Icon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1 truncate text-sm">
                <span className="sr-only">{t("vmBuilder.pic.bootN", { n: i + 1 })} </span>
                <span className="font-medium">{label}</span>
                <span className="text-muted-foreground"> · {what}</span>
              </span>
              {!fixed && (
                <span className="flex shrink-0 items-center">
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    disabled={i === 0}
                    aria-label={t("vmBuilder.boot.up", { name: label })}
                    title={t("vmBuilder.boot.up", { name: label })}
                    onClick={() => moveTo(i, i - 1)}
                  >
                    <ArrowUp />
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    disabled={i === booting.length - 1}
                    aria-label={t("vmBuilder.boot.down", { name: label })}
                    title={t("vmBuilder.boot.down", { name: label })}
                    onClick={() => moveTo(i, i + 1)}
                  >
                    <ArrowDown />
                  </Button>
                  {d.kind === "disk" && booting.filter((x) => x.kind === "disk").length > 1 && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t("vmBuilder.boot.exclude", { name: label })}
                      title={t("vmBuilder.boot.exclude", { name: label })}
                      onClick={() =>
                        apply(
                          booting.filter((x) => x !== d),
                          t("vmBuilder.boot.excluded", { name: label }),
                        )
                      }
                    >
                      <X />
                    </Button>
                  )}
                </span>
              )}
            </li>
          );
        })}
      </ol>
      {off.length > 0 && (
        <div className="flex flex-col gap-1">
          <p className="text-xs text-muted-foreground">{t("vmBuilder.boot.off")}</p>
          <ul className="flex flex-col gap-1">
            {off.map((d) => {
              const { label, what } = nameOf(d);
              return (
                <li
                  key={`${d.kind}${d.index}`}
                  className="flex items-center gap-1 rounded-md border border-dashed px-1 py-1"
                >
                  <span className="vb-boot" data-off="" aria-hidden>
                    –
                  </span>
                  <HardDrive aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1 truncate text-sm text-muted-foreground">
                    {label} · {what}
                  </span>
                  {!fixed && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() =>
                        apply([...booting, d], t("vmBuilder.boot.included", { name: label }))
                      }
                    >
                      <Plus />
                      {t("vmBuilder.boot.include")}
                    </Button>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      )}
      <p className="text-xs text-muted-foreground">{t("vmBuilder.boot.hint")}</p>
    </Card>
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
    v.confidential !== "" && t("vmBuilder.pic.confidential", { tech: techLabel(v.confidential) }),
    v.secureBoot && t("vmBuilder.pic.secureBoot"),
    v.tpm && "TPM",
    v.guestOs === "windows" && v.machine === "virt" && t("vmBuilder.pic.windowsArm"),
    v.guestAgent && t("vmBuilder.pic.agent"),
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <div className="cx-panel">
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
  // 그림 위 칩(설계 §8.6): 템플릿 바탕이면 놓을 때 비운 칸, 아니면 고급에서 고친 칸. 화면이 고른 에이전트 자동 설치
  // (계획 129 `agentDefault`)는 사람이 고친 칸이 아니다.
  const carried = template
    ? (b.s.cleared ?? [])
    : formOnly(v).filter((k) => b.s.agentChosen || k !== "agentInstall");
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
      <div className="vb-sep" role="separator" aria-label={t("vmBuilder.pic.required")}>
        <span>{t("vmBuilder.pic.required")}</span>
      </div>
      <div className="vb-pic">
        <div className="vb-stack">
          <Compute />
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
            <BootPanel />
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
          {/* 선택 칸은 오른쪽 열에서 배치·NIC 아래에 잇는다(왼쪽 VM 본체와 높이가 맞아 빈 자리가 준다) */}
          <div className="vb-sep" role="separator" aria-label={t("vmBuilder.pic.optional")}>
            <span>{t("vmBuilder.pic.optional")}</span>
          </div>
          <div className="vb-opt">
            <FirstBoot />
            <Protection />
            <Firmware />
            {/* 기밀 VM(계획 106)은 GPU를 쓰지 못한다 — 기밀을 고르면 GPU 칸을 빼고 청구도 비운다(고급 서랍) */}
            {!template && v.confidential === "" && hasGpus(b.ctx.nodes ?? undefined) && (
              <Suspense fallback={null}>
                <GpuSlot />
              </Suspense>
            )}
            <EncryptSlot />
          </div>
        </div>
      </div>
    </section>
  );
}
