// 이미지 받기 작성기 서랍(만들기 개편 CX-9 — 빠른 카드의 "자세히…"): [풀(여유 가장 큼 자동)] · [볼륨 이름] · [템플릿(끔/켬·이름)] ·
// 켜면 VM 패널 묶음(`vmBuilder/panelSet` — 계산·디스크·NIC·첫 부팅, 템플릿 배포와 같은 패널). 값·검사·요청은 카드와 같다
// (`images/create/download.ts`).
import { type ReactNode, useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ChoiceList, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import {
  autoPool,
  downloadProblems,
  downloadRequest,
  type DownloadValues,
  type DownloadWorld,
  IMAGE_VM,
  imageBase,
  initialDownload,
  poolOf,
  postDownload,
} from "@/images/create/download";
import { useDownloadWorld } from "@/images/create/world";
import { type CatalogEntry, defaultVolumeName } from "@/images/images";
import { formatBytes } from "@/lib/format";
import { poolCapacity } from "@/storage/pools";
import { GuestToolsOption } from "@/templates/GuestToolsOption";
import { vmPanels } from "@/vmBuilder/panelSet";

type DownloadRequest = components["schemas"]["CatalogDownloadRequest"];
type Ctx = CreateCtx<DownloadWorld>;
type P = PickerProps<DownloadValues, DownloadWorld>;

function Draft({
  p,
  children,
}: {
  p: P;
  children(d: DownloadValues, set: (patch: Partial<DownloadValues>) => void): ReactNode;
}) {
  const [d, setD] = useState(p.v);
  return (
    <PickerForm onApply={() => p.choose(d)}>
      {children(d, (patch) => setD((x) => ({ ...x, ...patch })))}
    </PickerForm>
  );
}

/** 문제 하나의 글(칸 오류) */
function errorOf(v: DownloadValues, w: DownloadWorld, field: string, tried?: boolean) {
  const p = downloadProblems(v, w).find((x) => x.field === field);
  return p && (tried || field !== "image-tmpl-name" || v.tmplName !== "") ? p.key : undefined;
}

function PoolPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const w = ctx.world;
  const pool = poolOf(v, w);
  return (
    <div id="image-pool" tabIndex={-1} className="outline-none">
      <ChoiceList
        label={t("volumes.pool")}
        empty={t("backups.noPools")}
        choices={w.pools.map((p) => {
          const free = poolCapacity(p, [...w.nodes]).reduce<number | null>(
            (m, c) => (m === null || c.free > m ? c.free : m),
            null,
          );
          return {
            id: p.name,
            label: p.name,
            detail: free === null ? undefined : t("vmSideCreate.free", { size: formatBytes(free) }),
            current: p.name === pool,
            onChoose: () => choose({ ...v, pool: p.name }),
          };
        })}
      />
    </div>
  );
}

function VolumePicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  return (
    <Draft p={p}>
      {(d, set) => (
        <Field
          id="image-name"
          label={t("vmSideCreate.images.volumeName")}
          error={errorOf(d, w, "image-name", p.tried)}
          help={t("vmSideCreate.help.images.volumeName")}
        >
          {(a11y) => (
            <Input
              id="image-name"
              autoComplete="off"
              placeholder={defaultVolumeName(w.entry)}
              value={d.name}
              onChange={(e) => set({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
    </Draft>
  );
}

function TemplatePicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  return (
    <div className="flex flex-col gap-3">
      <ChoiceList
        label={t("vmSideCreate.images.makeTemplate")}
        choices={[false, true].map((on) => ({
          id: String(on),
          label: t(on ? "vmSideCreate.images.templateOn" : "vmSideCreate.images.templateOff"),
          detail: on ? t("vmSideCreate.help.images.makeTemplate") : undefined,
          reason: on && !w.canTemplate ? t("vmSideCreate.images.templateNeeds") : undefined,
          current: p.v.template === on,
          onChoose: () =>
            on ? p.set({ ...p.v, template: true }) : p.choose({ ...p.v, template: false }),
        }))}
      />
      {p.v.template && (
        <GuestToolsOption
          id="image-guest-tools"
          checked={p.v.guestTools}
          onChange={(guestTools) => p.set({ ...p.v, guestTools })}
        />
      )}
      {p.v.template && (
        <Draft p={p}>
          {(d, set) => (
            <Field
              id="image-tmpl-name"
              label={t("vmSideCreate.images.templateName")}
              error={errorOf(d, w, "image-tmpl-name", p.tried)}
              help={t("vmSideCreate.help.images.templateName")}
            >
              {(a11y) => (
                <Input
                  id="image-tmpl-name"
                  autoComplete="off"
                  value={d.tmplName}
                  onChange={(e) => set({ tmplName: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          )}
        </Draft>
      )}
    </div>
  );
}

export function downloadSpec(
  t: TFunction,
  entry: CatalogEntry,
  start: (ctx: Ctx) => DownloadValues,
): ComposerSpec<DownloadValues, DownloadRequest, DownloadWorld> {
  return {
    id: "image-download",
    title: () => t("vmSideCreate.images.downloadTitle", { name: `${entry.title} (${entry.arch})` }),
    initial: start,
    cols: 2,
    panels: [
      {
        id: "pool",
        title: t("volumes.pool"),
        required: true,
        at: { col: 1, row: 1 },
        summary: (v, ctx) => poolOf(v, ctx.world),
        auto: (v, ctx) => {
          const best = v.pool === null ? autoPool(ctx.world) : null;
          return best ? t(`composer.why.${best.why}`) : null;
        },
        picker: (p) => <PoolPicker {...p} />,
      },
      {
        id: "volume",
        title: t("vmSideCreate.images.volumeName"),
        at: { col: 2, row: 1 },
        summary: (v, ctx) => v.name.trim() || defaultVolumeName(ctx.world.entry),
        auto: (v) => (v.name.trim() === "" ? t("vmSideCreate.images.why.volume") : null),
        picker: (p) => <VolumePicker {...p} />,
      },
      {
        id: "template",
        title: t("vmSideCreate.images.template"),
        wide: true,
        at: { col: 1, row: 2 },
        summary: (v) => (v.template ? v.tmplName : t("vmSideCreate.images.templateOff")),
        filled: () => true,
        picker: (p) => <TemplatePicker {...p} />,
      },
      ...vmPanels<DownloadValues, DownloadWorld>({
        t,
        opts: IMAGE_VM,
        get: (v) => v.vm,
        put: (v, vm) => ({ ...v, vm }),
        base: (ctx) => imageBase(ctx.world.entry),
        networks: (ctx) => ctx.world.networks,
        at: {
          compute: { col: 2, row: 2 },
          disks: { col: 1, row: 3 },
          nics: { col: 2, row: 3 },
          cloudInit: { col: 1, row: 4 },
        },
      }).map((panel) => ({
        ...panel,
        // 템플릿을 켤 때만
        visible: (v: DownloadValues, ctx: Ctx) => v.template && (panel.visible?.(v, ctx) ?? true),
      })),
    ],
    links: [{ from: "template", to: "compute" }],
    problems: (v, ctx) => downloadProblems(v, ctx.world),
    request: (v, ctx) => downloadRequest(v, ctx.world),
    submit: (req) => postDownload(t, entry, req),
    sentence: (v, ctx) =>
      t(v.template ? "vmSideCreate.images.sentenceTemplate" : "vmSideCreate.images.sentence", {
        image: `${ctx.world.entry.title} (${ctx.world.entry.arch})`,
        pool: poolOf(v, ctx.world) || "…",
        template: v.tmplName || "…",
      }),
  };
}

/** 이미지 받기 서랍: 빠른 카드가 넘긴 값(`start`)으로 연다. */
export function DownloadCreate({
  entry,
  start,
  onClose,
}: {
  entry: CatalogEntry;
  start?: DownloadValues;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const { world, ready } = useDownloadWorld(entry);
  const ctx: Ctx = { world, perms, folder: "", ready };
  const spec = useMemo(
    () => downloadSpec(t, entry, (c) => start ?? initialDownload(c.world)),
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, entry.id, entry.arch],
  );
  if (!ready) {
    return null;
  }
  return <Composer spec={spec} ctx={ctx} as="sheet" onClose={onClose} />;
}
