// 칸마다 고르기 창의 내용(VM 만들기 가운데 구성도): 예전 부품 상자에 있던 것을 그 칸의 창에서 고른다 — 디스크는 풀의 새
// 디스크·있는 볼륨, CD는 ISO·빈 드라이브, NIC는 네트워크(줄 창은 보안 그룹·주소도), 첫 부팅은 조각(사용자·SSH 키 등),
// 보호는 끄기·HA·HA 그룹, 배치는 자동·노드·영역, 계산은 크기 프리셋. 값은 놓기(`drop`)로 바꾸므로 놓기 규칙(`accepts` —
// 권한·개수·아키텍처·HA·SATA 포트)이 같고, 고를 수 없는 것은 까닭과 함께 흐리게 보인다. 아래에는 그 칸의 세부 칸(`Settings`).
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { type Choice, ChoiceList } from "@/composer/Choices";
import { nearestWorkspace } from "@/inventory/model";
import { NetworkGuideButton } from "@/networks/guide/NetworkGuideButton";
import { topicOfNetwork } from "@/networks/guide/topics";
import { useBuilder } from "@/vmBuilder/context";
import { CreateHereButton } from "@/vmBuilder/CreateHere";
import { Settings } from "@/vmBuilder/Inspector";
import { type T, partInfo, partLabel } from "@/vmBuilder/labels";
import { accepts } from "@/vmBuilder/model/accepts";
import { type Part, type PartOf, parts, SIZES } from "@/vmBuilder/model/parts";
import type { BuilderCtx, BuilderState } from "@/vmBuilder/model/state";
import { emptyCloudInit } from "@/vms/cloudInit";

/**
 * 공용 묶음(계획 102-4): 공간 안에 만들 때 어느 폴더에도 들지 않은 네트워크·풀은 "공용"으로 묶어 보인다(공간 것이 먼저 —
 * `sameSpaceFirst`). 공간 밖에 만들면 묶지 않는다.
 */
function isPublic(
  ctx: BuilderCtx,
  s: BuilderState,
  item: { spec: { folder?: string | null } } | undefined,
) {
  return (
    item !== undefined &&
    !item.spec.folder &&
    nearestWorkspace(ctx.folders, s.values.folder) !== null
  );
}

/** 부품 하나를 칸 `slot`에 고르는 것: 이름·정보, 놓을 수 없으면 까닭, 놓으면 경고 */
function partChoice(
  t: T,
  part: Part,
  slot: string,
  s: BuilderState,
  ctx: BuilderCtx,
  extra: { current?: boolean; group?: string; label?: string; onChoose(): void },
): Choice {
  const verdict = accepts(part, slot, s, ctx);
  const reason = verdict.ok
    ? undefined
    : verdict.reason
      ? t(verdict.reason.key, verdict.reason.values)
      : t("vmBuilder.pick.cannot");
  return {
    id: part.id,
    label: extra.label ?? partLabel(t, part),
    detail: partInfo(t, part) || undefined,
    warn: verdict.ok && verdict.warn ? t(verdict.warn.key, verdict.warn.values) : undefined,
    // 지금 값은 다시 골라도 그대로라 막지 않는다(✓로 보임).
    reason: extra.current ? undefined : reason,
    current: extra.current,
    group: extra.group,
    onChoose: extra.onChoose,
  };
}

/** 빈 CD 드라이브(ISO 없음) — ISO 부품으로 놓으면 드라이브를 더하거나 꺼낸다(같은 놓기 규칙). */
const EMPTY_ISO: PartOf<"iso"> = {
  id: "iso:",
  group: "media",
  name: "",
  kind: "iso",
  iso: "",
  pool: "",
  shared: true,
};

function useParts() {
  const b = useBuilder();
  return parts(b.s, b.ctx);
}

/** 계산: 크기 프리셋 + 밀대·숫자 칸·CPU 모델 */
export function ComputePicker() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const sizes = useParts().filter((p): p is PartOf<"size"> => p.kind === "size");
  return (
    <>
      <ChoiceList
        label={t("vmBuilder.pick.sizes")}
        choices={sizes.map((p) =>
          partChoice(t, p, "compute", b.s, b.ctx, {
            current:
              v.sockets === 1 &&
              Number(v.cores) === SIZES[p.size].cores &&
              Number(v.memory) === SIZES[p.size].memory,
            onChoose: () => b.choose(p, "compute"),
          }),
        )}
      />
      <Settings id="compute" />
    </>
  );
}

/** 디스크 더하기: 풀의 새 디스크, 있는 볼륨 */
export function DisksPicker() {
  const { t } = useTranslation();
  const b = useBuilder();
  const all = useParts().filter((p) => p.kind === "pool" || p.kind === "volume");
  return (
    <>
      <ChoiceList
        label={t("vmBuilder.pick.disks")}
        empty={t("vmBuilder.pick.noDisks")}
        choices={all.map((p) =>
          partChoice(t, p, "disks", b.s, b.ctx, {
            group: t(
              p.kind !== "pool"
                ? "vmBuilder.pick.volumes"
                : isPublic(
                      b.ctx,
                      b.s,
                      b.ctx.pools.find((x) => x.name === p.pool),
                    )
                  ? "vmBuilder.pick.newDiskShared"
                  : "vmBuilder.pick.newDisk",
            ),
            onChoose: () => b.choose(p, "disks"),
          }),
        )}
      />
      {b.s.base.kind !== "template" && <CreateHereButton kind="pool" slot="disks" />}
    </>
  );
}

/** 디스크 한 줄: 새 디스크면 풀 바꾸기, 그리고 세부 칸 */
export function DiskPicker({ index }: { index: number }) {
  const { t } = useTranslation();
  const b = useBuilder();
  const d = b.s.values.disks[index];
  const slot = `disks.${index}`;
  const pools = useParts().filter((p): p is PartOf<"pool"> => p.kind === "pool");
  return (
    <>
      {d?.kind === "new" && b.s.base.kind !== "template" && (
        <ChoiceList
          label={t("vmBuilder.pick.pool")}
          choices={pools.map((p) =>
            partChoice(t, p, slot, b.s, b.ctx, {
              label: p.pool,
              current: p.pool === d.pool,
              group: isPublic(
                b.ctx,
                b.s,
                b.ctx.pools.find((x) => x.name === p.pool),
              )
                ? t("vmBuilder.pick.shared")
                : undefined,
              onChoose: () => b.choose(p, slot),
            }),
          )}
        />
      )}
      {d?.kind === "new" && b.s.base.kind !== "template" && (
        <CreateHereButton kind="pool" slot={slot} />
      )}
      <Settings id={slot} />
    </>
  );
}

/** CD: ISO 목록과 빈 드라이브. `index`가 있으면 그 드라이브에 넣기(빈 드라이브는 꺼내기), 없으면 드라이브 더하기 */
export function CdromPicker({ index }: { index?: number }) {
  const { t } = useTranslation();
  const b = useBuilder();
  const slot = index === undefined ? "cdroms" : `cdroms.${index}`;
  const now = index === undefined ? null : (b.s.values.cdroms[index]?.iso ?? "");
  const isos = useParts().filter((p): p is PartOf<"iso"> => p.kind === "iso");
  const choices = [
    partChoice(t, EMPTY_ISO, slot, b.s, b.ctx, {
      label: t(index === undefined ? "vmBuilder.pick.emptyDrive" : "vmBuilder.pick.eject"),
      current: now === "",
      onChoose: () => b.choose(EMPTY_ISO, slot),
    }),
    ...isos.map((p) =>
      partChoice(t, p, slot, b.s, b.ctx, {
        group: t("vmBuilder.pick.isos"),
        current: now === p.iso,
        onChoose: () => b.choose(p, slot),
      }),
    ),
  ];
  // 빈 드라이브에는 정보 줄이 없다.
  choices[0] = {
    ...choices[0]!,
    detail: t(index === undefined ? "vmBuilder.pick.emptyDriveText" : "vmBuilder.pick.ejectText"),
  };
  return (
    <>
      <ChoiceList label={t("vmBuilder.pick.isos")} choices={choices} />
      <CreateHereButton kind="iso" slot={slot} />
      {index !== undefined && <Settings id={slot} />}
    </>
  );
}

/** NIC 더하기: 네트워크 */
export function NicsPicker() {
  const { t } = useTranslation();
  const b = useBuilder();
  const nets = useParts().filter((p) => p.kind === "network");
  return (
    <>
      <ChoiceList
        label={t("vmBuilder.pick.networks")}
        choices={nets.map((p) =>
          partChoice(t, p, "nics", b.s, b.ctx, {
            group: isPublic(
              b.ctx,
              b.s,
              b.ctx.networks.find((x) => x.name === p.network),
            )
              ? t("vmBuilder.pick.shared")
              : undefined,
            onChoose: () => b.choose(p, "nics"),
          }),
        )}
      />
      <div className="flex flex-wrap gap-1">
        <CreateHereButton kind="network" slot="nics" />
        <NetworkGuideButton topic="overview" />
      </div>
    </>
  );
}

/** NIC 한 줄: 네트워크 바꾸기, 보안 그룹(다시 고르면 뺌), 첫 부팅 주소, 그리고 세부 칸 */
export function NicPicker({ index }: { index: number }) {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const n = v.nics[index];
  const slot = `nics.${index}`;
  const all = useParts();
  if (!n) {
    return null;
  }
  const net = v.cloudInit.enabled ? v.cloudInit.networks[index] : undefined;
  const choices: Choice[] = all.flatMap((p): Choice[] => {
    switch (p.kind) {
      case "network":
        return [
          partChoice(t, p, slot, b.s, b.ctx, {
            group: t("vmBuilder.pick.networks"),
            current: p.network === n.network,
            onChoose: () => b.choose(p, slot),
          }),
        ];
      case "sg": {
        const on = n.securityGroups.includes(p.sg);
        return [
          partChoice(t, p, slot, b.s, b.ctx, {
            group: t("vmBuilder.inspect.groups"),
            current: on,
            onChoose: () => {
              if (!on) {
                b.choose(p, slot);
                return;
              }
              b.record({
                ...b.s,
                values: {
                  ...v,
                  nics: v.nics.map((x, j) =>
                    j === index
                      ? { ...x, securityGroups: x.securityGroups.filter((g) => g !== p.sg) }
                      : x,
                  ),
                },
              });
              b.select(null);
              b.flash(slot);
              b.announce(t("vmBuilder.pick.removed", { item: p.sg }));
            },
          }),
        ];
      }
      case "addr":
        return [
          partChoice(t, p, slot, b.s, b.ctx, {
            group: t("vmBuilder.pick.address"),
            current: net?.ipv4 === p.mode,
            onChoose: () => b.choose(p, slot),
          }),
        ];
      default:
        return [];
    }
  });
  return (
    <>
      <ChoiceList label={t("vmBuilder.pick.nicChoices")} choices={choices} />
      <div className="flex flex-wrap gap-1">
        <CreateHereButton kind="network" slot={slot} />
        <CreateHereButton kind="security-group" slot={slot} />
        <NetworkGuideButton
          topic={topicOfNetwork(b.ctx.networks.find((x) => x.name === n.network))}
        />
      </div>
      <Settings id={slot} />
    </>
  );
}

/** 첫 부팅: 조각(고르면 켜지고 창은 그대로 — 아래 칸을 채움), 켜졌으면 폼의 cloud-init 칸과 끄기 */
export function CloudInitPicker() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const snippets = useParts().filter((p): p is PartOf<"ci"> => p.kind === "ci");
  return (
    <>
      <ChoiceList
        label={t("vmBuilder.pick.snippets")}
        focus={!v.cloudInit.enabled}
        choices={snippets.map((p) =>
          partChoice(t, p, "cloudInit", b.s, b.ctx, {
            onChoose: () => b.choose(p, "cloudInit", true),
          }),
        )}
      />
      {v.cloudInit.enabled && (
        <>
          <Settings id="cloudInit" />
          <NetworkGuideButton topic="addressing" />
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="self-start"
            disabled={b.busy}
            onClick={() => {
              b.record({
                ...b.s,
                values: { ...v, cloudInit: emptyCloudInit() },
              });
              b.select(null);
              b.flash("cloudInit");
              b.announce(t("vmBuilder.pick.ciOff"));
            }}
          >
            {t("vmBuilder.pick.ciOff")}
          </Button>
        </>
      )}
    </>
  );
}

/** 보호: 끄기, HA, HA 그룹 */
export function ProtectionPicker() {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const all = useParts().filter((p) => p.kind === "ha" || p.kind === "haGroup");
  const off: Choice = {
    id: "off",
    label: t("vmBuilder.pick.haOff"),
    current: !v.ha,
    onChoose: () => {
      if (v.ha) {
        b.record({ ...b.s, values: { ...v, ha: false, haGroup: "" } });
        b.flash("protection");
        b.announce(t("vmBuilder.pick.haOff"));
      }
      b.select(null);
    },
  };
  return (
    <>
      <ChoiceList
        label={t("vmBuilder.slot.protection")}
        choices={[
          off,
          ...all.map((p) =>
            partChoice(t, p, "protection", b.s, b.ctx, {
              group: p.kind === "haGroup" ? t("vmBuilder.inspect.haGroup") : undefined,
              current: p.kind === "ha" ? v.ha && !v.haGroup : v.ha && v.haGroup === p.haGroup,
              onChoose: () => b.choose(p, "protection"),
            }),
          ),
        ]}
      />
      <Settings id="protection" />
    </>
  );
}

/** 배치: 자동, 노드(못 쓰면 흐림), 장애 영역. 노드를 읽지 못하면 서버가 고른다. */
export function PlacementPicker() {
  const { t } = useTranslation();
  const b = useBuilder();
  const s = b.s;
  const all = useParts().filter((p) => p.group === "placement");
  if (b.ctx.nodes === null) {
    return <p className="text-xs text-muted-foreground">{t("vmBuilder.page.placementServer")}</p>;
  }
  const group = (p: Part) =>
    p.kind === "node"
      ? t("vmBuilder.pick.nodes")
      : p.kind === "zone"
        ? t("vmBuilder.pick.zones")
        : undefined;
  return (
    <>
      <ChoiceList
        label={t("vmBuilder.slot.placement")}
        choices={all.map((p) =>
          partChoice(t, p, "placement", s, b.ctx, {
            group: group(p),
            current:
              p.kind === "auto"
                ? !s.zone && !s.values.node
                : p.kind === "node"
                  ? !s.zone && s.values.node === p.node
                  : p.kind === "zone" && s.zone?.value === p.value,
            onChoose: () => b.choose(p, "placement"),
          }),
        )}
      />
      <Settings id="placement" />
    </>
  );
}
