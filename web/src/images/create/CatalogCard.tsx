// 이미지 카탈로그 더하기 빠른 카드(만들기 개편 CX-9, 설계 §10 줄 40): URL을 먼저 넣으면 파일 이름에서 id·제목·배포판·판·아키텍처·
// 형식을 추측해(`fromUrl`) "자동" 칩으로 채운다 — 사람이 고친 칸은 더 바뀌지 않는다. 보이는 칸은 URL과 체크섬(배포처 체크섬 파일
// 또는 해시) 둘, "자세히…"는 열한 칸을 모두 카드 안에 펼친다. 요청은 옛 대화상자 그대로(`POST /image-catalog` — 같은 본문).
import { useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { type QuickChip, QuickCreate } from "@/composer/QuickCreate";
import { fromUrl } from "@/composer/suggest";
import { type Arch, ARCHES, type CatalogImage, digestError, validCatalogId } from "@/images/images";
import { urlError } from "@/isos/isos";
import { gibToBytes } from "@/vms/form";

type Schemas = components["schemas"];
type ChecksumKind = Schemas["Checksum"]["kind"];
type Firmware = Schemas["Firmware"];
type Format = "qcow2" | "raw";

/** 카드의 값: null은 URL에서 추측한 값(자동) */
export interface CatalogValues {
  url: string;
  kind: ChecksumKind;
  checksum: string;
  id: string | null;
  title: string | null;
  os: string | null;
  version: string | null;
  arch: Arch | null;
  format: Format | null;
  firmware: Firmware;
  defaultUser: string;
  size: string;
}

const PRETTY: Record<string, string> = {
  ubuntu: "Ubuntu",
  debian: "Debian",
  rocky: "Rocky Linux",
  almalinux: "AlmaLinux",
  centos: "CentOS",
  fedora: "Fedora",
  opensuse: "openSUSE",
  alpine: "Alpine",
  rhel: "RHEL",
  windows: "Windows",
  freebsd: "FreeBSD",
};

/** 카탈로그 id 규칙(`validCatalogId`)에 맞춘 글 */
function toCatalogId(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9.-]+/g, "-")
    .replace(/^[.-]+/, "")
    .slice(0, 57)
    .replace(/[.-]+$/, "");
}

/** URL에서 추측한 칸들 */
export function guessCatalog(url: string) {
  const g = fromUrl(url);
  const stem = g.file.replace(/\.(qcow2|img|raw|iso)$/i, "");
  const named = g.os && g.version;
  return {
    id: toCatalogId(named ? `${g.os}-${g.version}` : stem),
    title: named ? `${PRETTY[g.os!] ?? g.os} ${g.version}` : stem,
    os: g.os ?? "",
    version: g.version ?? "",
    arch: g.arch ?? ("x86_64" as Arch),
    format: (g.format === "raw" ? "raw" : "qcow2") as Format,
    guessed: {
      id: stem !== "",
      os: g.os !== undefined,
      version: g.version !== undefined,
      arch: g.arch !== undefined,
      format: g.format !== undefined && g.format !== "iso",
    },
  };
}

/** 추측을 덮은 값 */
export function resolveCatalog(v: CatalogValues) {
  const g = guessCatalog(v.url);
  return {
    id: v.id ?? g.id,
    title: v.title ?? g.title,
    os: v.os ?? g.os,
    version: v.version ?? g.version,
    arch: v.arch ?? g.arch,
    format: v.format ?? g.format,
  };
}

/** 칸 오류(칸 이름 → 번역 키 — 옛 대화상자 검사 그대로) */
export function catalogErrors(v: CatalogValues): Record<string, string> {
  const r = resolveCatalog(v);
  const found: Record<string, string> = {};
  const badUrl = urlError(v.url.trim());
  if (badUrl) {
    found.url = badUrl;
  }
  const sum = v.checksum.trim();
  const badSum = v.kind === "sums" ? urlError(sum) : digestError(v.kind, sum);
  if (badSum) {
    found.checksum = badSum;
  }
  if (!validCatalogId(r.id)) {
    found.id = "vmSideCreate.images.errors.id";
  }
  for (const [field, value] of [
    ["title", r.title],
    ["os", r.os],
    ["version", r.version],
  ] as const) {
    if (value.trim() === "") {
      found[field] = "vmSideCreate.images.errors.required";
    }
  }
  if (r.arch === "aarch64" && v.firmware === "bios") {
    found.firmware = "vmSideCreate.images.errors.aarch64Bios";
  }
  if (v.size.trim() !== "" && gibToBytes(v.size.trim()) === undefined) {
    found.size = "vmForm.errors.size";
  }
  return found;
}

/** 옛 대화상자의 본문 그대로 */
export function catalogRequest(v: CatalogValues): CatalogImage {
  const r = resolveCatalog(v);
  const sum = v.checksum.trim();
  const size = v.size.trim() === "" ? 0 : gibToBytes(v.size.trim());
  return {
    id: r.id,
    title: r.title.trim(),
    os: r.os.trim(),
    version: r.version.trim(),
    arch: r.arch,
    url: v.url.trim(),
    checksum:
      v.kind === "sums" ? { kind: v.kind, url: sum } : { kind: v.kind, value: sum.toLowerCase() },
    source_format: r.format,
    firmware: v.firmware,
    ...(v.defaultUser.trim() !== "" && { default_user: v.defaultUser.trim() }),
    ...(size ? { min_size_bytes: size } : {}),
  };
}

export const EMPTY_CATALOG: CatalogValues = {
  url: "",
  kind: "sums",
  checksum: "",
  id: null,
  title: null,
  os: null,
  version: null,
  arch: null,
  format: null,
  firmware: "uefi",
  defaultUser: "",
  size: "",
};

const FIELDS = "grid items-start gap-3 sm:grid-cols-2";

export function CatalogCard({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [more, setMore] = useState(false);

  /** 글 칸 하나 */
  const text = (
    field: string,
    label: string,
    value: string,
    set: (v: string) => void,
    extra: { hint?: string; mono?: boolean; type?: string; placeholder?: string } = {},
  ) => (
    <Field id={`catalog-${field}`} label={label} help={extra.hint}>
      {(a11y) => (
        <Input
          id={`catalog-${field}`}
          type={extra.type}
          className={extra.mono ? "font-mono" : undefined}
          autoComplete="off"
          placeholder={extra.placeholder}
          value={value}
          onChange={(e) => set(e.target.value)}
          {...a11y}
        />
      )}
    </Field>
  );
  const select = <T extends string>(
    field: string,
    label: string,
    value: T,
    options: readonly (readonly [T, string])[],
    set: (v: T) => void,
    hint?: string,
  ) => (
    <Field id={`catalog-${field}`} label={label} help={hint}>
      {(a11y) => (
        <NativeSelect
          id={`catalog-${field}`}
          className="w-full"
          value={value}
          onChange={(e) => set(e.target.value as T)}
          {...a11y}
        >
          {options.map(([id, name]) => (
            <NativeSelectOption key={id} value={id}>
              {name}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
    </Field>
  );

  // 숨은 칸들(칩·"자세히…")
  const hidden = (v: CatalogValues, set: (patch: Partial<CatalogValues>) => void) => {
    const r = resolveCatalog(v);
    return {
      name: (
        <div className={FIELDS}>
          {text("id", t("vmSideCreate.images.id"), r.id, (id) => set({ id }), {
            hint: t("vmSideCreate.images.idHint"),
            mono: true,
          })}
          {text("title", t("vmSideCreate.images.title"), r.title, (title) => set({ title }), {
            hint: t("vmSideCreate.help.images.add.title"),
          })}
        </div>
      ),
      os: (
        <div className={FIELDS}>
          {text("os", t("vmSideCreate.images.os"), r.os, (os) => set({ os }), {
            hint: t("vmSideCreate.help.images.add.os"),
          })}
          {text(
            "version",
            t("vmSideCreate.images.version"),
            r.version,
            (version) => set({ version }),
            {
              hint: t("vmSideCreate.help.images.add.version"),
            },
          )}
        </div>
      ),
      arch: select(
        "arch",
        t("images.arch"),
        r.arch,
        ARCHES.map((a) => [a, a] as const),
        (arch) => set({ arch }),
        t("vmSideCreate.help.images.add.arch"),
      ),
      format: (
        <div className={FIELDS}>
          {select(
            "format",
            t("uploads.sourceFormat"),
            r.format,
            [
              ["qcow2", "qcow2"],
              ["raw", "raw"],
            ] as const,
            (format) => set({ format }),
            t("vmSideCreate.help.images.add.format"),
          )}
          {select(
            "firmware",
            t("vms.firmware"),
            v.firmware,
            [
              ["uefi", "UEFI"],
              ["bios", "BIOS"],
            ] as const,
            (firmware) => set({ firmware }),
            t("vmSideCreate.help.images.add.firmware"),
          )}
        </div>
      ),
      user: (
        <div className={FIELDS}>
          {text(
            "user",
            t("vmSideCreate.images.defaultUser"),
            v.defaultUser,
            (defaultUser) => set({ defaultUser }),
            { hint: t("vmSideCreate.help.images.add.defaultUser") },
          )}
          {text("size", t("vmSideCreate.images.minSize"), v.size, (size) => set({ size }), {
            hint: t("vmSideCreate.help.images.add.minSize"),
          })}
        </div>
      ),
    };
  };

  return (
    <QuickCreate<CatalogValues>
      title={t("vmSideCreate.images.addTitle")}
      openLabel={t("images.add")}
      submitLabel={t("images.add")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => ({ ...EMPTY_CATALOG })}
      fields={(v, set) => {
        const parts = hidden(v, set);
        return (
          <div className="flex flex-col gap-3">
            <div className={FIELDS}>
              {text("url", t("downloads.url"), v.url, (url) => set({ url }), {
                type: "url",
                hint: t("vmSideCreate.help.images.add.url"),
                placeholder: "https://…/noble-server-cloudimg-amd64.img",
              })}
              <div className="grid items-start gap-3 sm:grid-cols-[minmax(0,10rem)_minmax(0,1fr)]">
                {select(
                  "kind",
                  t("images.checksum"),
                  v.kind,
                  (["sums", "sha256", "sha512"] as const).map(
                    (k) => [k, t(`images.checksums.${k}`)] as const,
                  ),
                  (kind) => set({ kind }),
                )}
                {text(
                  "checksum",
                  v.kind === "sums"
                    ? t("vmSideCreate.images.sumsUrl")
                    : t("vmSideCreate.images.digest"),
                  v.checksum,
                  (checksum) => set({ checksum }),
                  {
                    mono: v.kind !== "sums",
                    hint: t(
                      v.kind === "sums"
                        ? "vmSideCreate.help.images.add.sumsUrl"
                        : "vmSideCreate.help.images.add.digest",
                    ),
                  },
                )}
              </div>
            </div>
            {more && (
              <>
                {parts.name}
                {parts.os}
                <div className={FIELDS}>{parts.arch}</div>
                {parts.format}
                {parts.user}
              </>
            )}
          </div>
        );
      }}
      chips={(v, set) => {
        if (more) {
          return [];
        }
        const r = resolveCatalog(v);
        const g = guessCatalog(v.url).guessed;
        const why = t("vmSideCreate.images.why.url");
        const parts = hidden(v, set);
        const chip = (
          id: string,
          label: string,
          value: string,
          auto: boolean,
          field: ReactNode,
        ): QuickChip => ({ id, label, value: value || "—", why: auto ? why : undefined, field });
        return [
          chip(
            "name",
            t("vmSideCreate.images.id"),
            r.id,
            v.id === null && v.title === null && g.id,
            parts.name,
          ),
          chip(
            "os",
            t("vmSideCreate.images.os"),
            [r.os, r.version].filter(Boolean).join(" "),
            v.os === null && v.version === null && g.os,
            parts.os,
          ),
          chip("arch", t("images.arch"), r.arch, v.arch === null && g.arch, parts.arch),
          chip(
            "format",
            t("uploads.sourceFormat"),
            `${r.format} · ${v.firmware.toUpperCase()}`,
            v.format === null && g.format,
            parts.format,
          ),
          chip("user", t("vmSideCreate.images.defaultUser"), v.defaultUser, false, parts.user),
        ];
      }}
      problem={(v) => {
        const first = Object.entries(catalogErrors(v))[0];
        if (!first) {
          return null;
        }
        const [field, key] = first;
        const label: Record<string, string> = {
          url: t("downloads.url"),
          checksum: t("images.checksum"),
          id: t("vmSideCreate.images.id"),
          title: t("vmSideCreate.images.title"),
          os: t("vmSideCreate.images.os"),
          version: t("vmSideCreate.images.version"),
          firmware: t("vms.firmware"),
          size: t("vmSideCreate.images.minSize"),
        };
        return `${label[field] ?? field}: ${t(key)}`;
      }}
      onMore={more ? undefined : () => setMore(true)}
      onCreate={async (v) => {
        await call(api.POST("/image-catalog", { body: catalogRequest(v) }));
        await queryClient.invalidateQueries({ queryKey: ["image-catalog"] });
        setMore(false);
      }}
    />
  );
}
