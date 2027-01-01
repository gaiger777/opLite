// OS 고르기(계획 77-5 리뷰 I1): 용도 카드는 디스크에 OS를 넣지 않는다. 리눅스·웹·DB 카드는 고른 직후 그림 위에 이 카드를
// 열어(구성도 머리의 "OS 고르기" 단추에 붙은 고르기 창) 템플릿(이미지 라이브러리에서 받은 이미지는 템플릿이 된다 — 디스크를 그 이미지에서 복사)이나 설치 ISO(CD 드라이브,
// 먼저 부팅)를 고르게 한다. Windows는 설치 ISO와 virtio 드라이버 ISO(둘째 CD — x86_64는 선택, Arm은 꼭 필요)다. 고르지 않아도 되고 그때는 검사가
// "부팅할 OS가 없습니다"라고 경고한다. 값은 놓기(`drop`)로 바꾸므로 놓기 규칙(아키텍처·HA·SATA 포트)이 같다.
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { ChoiceList } from "@/composer/Choices";
import { formatMib } from "@/lib/format";
import { useBuilder } from "@/vmBuilder/context";
import { CreateHereButton } from "@/vmBuilder/CreateHere";
import type { Thing } from "@/vmBuilder/labels";
import { drop } from "@/vmBuilder/model/drop";
import { type Part, type PartOf, parts } from "@/vmBuilder/model/parts";
import { insertImage, insertIso } from "@/vmBuilder/model/purposes";
import { imageVolumes, whereOf } from "@/images/library";
import { formatBytes } from "@/lib/format";

export function OsPicker() {
  const { t } = useTranslation();
  const b = useBuilder();
  const s = b.s;
  const all = parts(s, b.ctx);
  const isos = all.filter((p): p is PartOf<"iso"> => p.kind === "iso");
  const templates = all.filter((p): p is PartOf<"template"> => p.kind === "template");
  const windows = s.preset === "windows";
  // Arm(virt)의 Windows 11 ARM64는 드라이버 ISO가 꼭 필요하다(virtio 디스크·NIC).
  const arm = windows && s.values.machine === "virt" ? "Arm" : "";
  const o = (key: string, values?: Record<string, unknown>) => t(`vmBuilder.os.${key}`, values);
  const done = (said: string) => {
    b.select(null);
    b.flash("disks");
    b.announce(said);
  };
  /** 템플릿에서: 바탕을 템플릿으로 바꾸고 카드의 vCPU·메모리는 지킨다. */
  const fromTemplate = (part: PartOf<"template">) => {
    const v = s.values;
    const next = drop(s, { ...part, label: part.name } as Thing, "vm", b.ctx);
    if (next !== s) {
      b.record({
        ...next,
        values: { ...next.values, sockets: v.sockets, cores: v.cores, memory: v.memory },
      });
      done(o("fromTemplate", { name: part.name }));
    }
  };
  const iso = (part: PartOf<"iso">, which: "install" | "drivers") => {
    const next = insertIso(s, b.ctx, part.iso, which);
    if (next !== s) {
      b.record(next);
      if (which === "install" && !windows) {
        done(o("inserted", { name: part.iso }));
      } else {
        b.flash("cdroms");
        b.announce(o("inserted", { name: part.iso }));
      }
    }
  };
  const cd = (i: number) => s.values.cdroms[i]?.iso ?? "";
  // 이미지 라이브러리(계획 116): 준비된 이미지를 첫 디스크의 복사 원본으로
  const images = imageVolumes(b.ctx.volumes).filter((v) => v.status.phase === "ready");
  const fromImage = (name: string) => {
    const next = insertImage(s, b.ctx, name);
    if (next !== s) {
      b.record(next);
      done(o("fromImage", { name }));
    }
  };
  return (
    <>
      <p className="text-xs text-muted-foreground">{o(windows ? `windowsText${arm}` : "text")}</p>
      {!windows && (
        <div className="flex flex-col gap-1">
          <h3 className="text-xs font-medium text-muted-foreground">{o("images")}</h3>
          <ChoiceList
            label={o("images")}
            empty={o("noImages")}
            focus={false}
            choices={images.map((v) => {
              const where = whereOf(v, b.ctx.pools, b.ctx.nodes ?? []);
              return {
                id: `image:${v.name}`,
                label: v.name,
                detail: o("imageInfo", {
                  size: formatBytes(v.spec.size_bytes),
                  where: where.shared
                    ? t("vmBuilder.info.shared")
                    : `${t("vmBuilder.info.local")}${where.node ? ` · ${where.node}` : ""}`,
                }),
                current: s.values.disks[0]?.from === v.name,
                onChoose: () => fromImage(v.name),
              };
            })}
          />
          <CreateHereButton kind="image" slot="os.image" />
        </div>
      )}
      {!windows && (
        <Choices
          title={o("templates")}
          empty={o("noTemplates")}
          list={templates}
          detail={(p) =>
            t("vmBuilder.info.template", {
              vcpus: p.vcpus,
              memory: formatMib(p.memory),
              count: p.disks,
            })
          }
          onPick={fromTemplate}
        />
      )}
      <Choices
        title={o(windows ? `installIso${arm}` : "iso")}
        empty={o("noIsos")}
        list={isos}
        current={cd(0)}
        onPick={(p) => iso(p, "install")}
      />
      <CreateHereButton kind="iso" slot="os.install" />
      {windows && (
        <>
          <Choices
            title={o(`driversIso${arm}`)}
            empty={o("noIsos")}
            list={isos}
            current={cd(1)}
            onPick={(p) => iso(p, "drivers")}
          />
          <CreateHereButton kind="iso" slot="os.drivers" />
        </>
      )}
      <Button
        type="button"
        size="sm"
        variant="outline"
        className="self-start"
        onClick={() => b.select(null)}
      >
        {windows ? o("done") : o("later")}
      </Button>
    </>
  );
}

function Choices<P extends Part>({
  title,
  empty,
  list,
  current,
  detail,
  onPick,
}: {
  title: string;
  empty: string;
  list: P[];
  current?: string;
  detail?(p: P): string;
  onPick(p: P): void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1">
      <h3 className="text-xs font-medium text-muted-foreground">{title}</h3>
      <ChoiceList
        label={title}
        empty={empty}
        focus={false}
        choices={list.map((p) => ({
          id: p.id,
          label: p.name,
          detail: detail?.(p),
          reason: p.blocked && t(p.blocked.key, p.blocked.values),
          current: current !== undefined && current === p.name,
          onChoose: () => onPick(p),
        }))}
      />
    </div>
  );
}
