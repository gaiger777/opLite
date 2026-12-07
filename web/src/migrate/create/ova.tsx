// OVA·OVF 원본(새 이전 작성기 — CX-10): [원본] · [파일](접속한 노드로 간다) · [이름](파일 이름에서). 만들기는 옛 흐름 그대로
// 올리기를 시작하고(진행률은 알림 — `startOvaUpload`), 화면은 같은 자리에서 대상 맞추기(`?import=`)로 넘어가 다 올리고 서버가
// 풀어 보기를 기다린다.
import type { TFunction } from "i18next";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { Permissions } from "@/auth/permissions";
import { Field } from "@/components/Field";
import { FilePicker } from "@/components/FilePicker";
import { Input } from "@/components/ui/input";
import { PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { formatBytes } from "@/lib/format";
import { importNameError } from "@/imports/imports";
import { type FlowHost, sourcePanel } from "@/migrate/create/common";
import { sourceOf } from "@/migrate/sources";
import { nameFromFile } from "@/storage/upload";

export interface OvaValues {
  file: File | null;
  name: string;
  /** 이름을 제안한 파일 이름(고친 이름은 둔다) */
  namedFor: string;
}

export interface OvaWorld {
  imports: readonly string[];
  /** 파일이 가는 노드(접속한 노드) — 모르면 null */
  node: string | null;
}

type P = PickerProps<OvaValues, OvaWorld>;
export interface OvaRequest {
  name: string;
  file_name: string;
}

export const initialOva = (): OvaValues => ({ file: null, name: "", namedFor: "" });

export function ovaProblems(v: OvaValues, w: OvaWorld): Problem[] {
  const out: Problem[] = [];
  if (!v.file) {
    out.push({ at: "file", key: "uploads.errors.file", level: "error", source: "browser" });
  }
  if (w.node === null) {
    out.push({ at: "file", key: "uploads.unknownNode", level: "error", source: "browser" });
  }
  const name = importNameError(v.name, w.imports);
  if (name) {
    out.push({ at: "name", key: name, level: "error", source: "browser", field: "ova-name" });
  }
  return out;
}

function FilePanel({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2">
      <Field
        id="ova-file"
        label={t("migrateCreate.ova.file")}
        help={t("migrateCreate.ova.fileHint", { node: ctx.world.node ?? "—" })}
      >
        {(a11y) => (
          <FilePicker
            id="ova-file"
            accept=".ova"
            file={v.file}
            clearable
            onChange={(file) =>
              choose({
                ...v,
                file,
                // 이름은 파일 이름에서(고친 이름은 둔다)
                ...(file && (v.name === "" || v.name === nameFromFile(v.namedFor))
                  ? { name: nameFromFile(file.name), namedFor: file.name }
                  : {}),
              })
            }
            {...a11y}
          />
        )}
      </Field>
    </div>
  );
}

function NamePanel(p: P) {
  const { t } = useTranslation();
  const [name, setName] = useState(p.v.name);
  const error = importNameError(name, p.ctx.world.imports);
  return (
    <PickerForm onApply={() => p.choose({ ...p.v, name })}>
      <Field
        id="ova-name"
        label={t("common.name")}
        error={(p.tried || name !== "") && error ? error : undefined}
        help={t("migrateCreate.ova.nameHint")}
      >
        {(a11y) => (
          <Input
            id="ova-name"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

export function ovaSpec(
  t: TFunction,
  host: FlowHost,
  perms: Pick<Permissions, "has" | "reads">,
  deps: { send(file: File, name: string): void },
): ComposerSpec<OvaValues, OvaRequest, OvaWorld> {
  let file: File | null = null;
  return {
    id: "migration-ova",
    opens: true,
    title: () => t("migrations.wizard.title"),
    initial: () => (host.kept as OvaValues | undefined) ?? initialOva(),
    cols: 2,
    panels: [
      sourcePanel(t, sourceOf("ova")!, host, perms),
      {
        id: "file",
        title: t("migrateCreate.ova.file"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        summary: (v) => (v.file ? `${v.file.name} · ${formatBytes(v.file.size)}` : ""),
        picker: (p) => <FilePanel {...p} />,
      },
      {
        id: "name",
        title: t("common.name"),
        required: true,
        at: { col: 2, row: 2 },
        summary: (v) => v.name,
        auto: (v) =>
          v.name !== "" && v.name === nameFromFile(v.namedFor) ? t("migrateCreate.ova.why") : null,
        picker: (p) => <NamePanel {...p} />,
      },
    ],
    problems: (v, ctx: CreateCtx<OvaWorld>) => ovaProblems(v, ctx.world),
    request: (v) => {
      file = v.file;
      return { name: v.name, file_name: v.file?.name ?? "" };
    },
    submit: async (req) => {
      // 진행률은 알림에 보인다. 화면은 대상 맞추기에서 다 올리기를 기다린다.
      deps.send(file!, req.name);
      return {
        name: req.name,
        href: `/migrations/-new?source=ova&import=${encodeURIComponent(req.name)}`,
      };
    },
    sentence: (v, ctx) =>
      t("migrateCreate.ova.sentence", {
        file: v.file?.name ?? "…",
        name: v.name || "…",
        node: ctx.world.node ?? "—",
      }),
  };
}
