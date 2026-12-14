// VM 만들기의 암호화 칸(계획 103 §9): 구성도 선 아래 칸을 누르면 "디스크와 vTPM 암호화" 체크와 키 공급자 고르기(기본 공급자를
// 미리 고름). 켜면 새 디스크는 암호화 볼륨으로, VM은 암호화 VM(`spec.encryption`)으로 만든다(`requests.ts`). 빈 VM 바탕만 —
// 템플릿 배포는 원본을 따른다. 모든 노드가 기능을 모르거나 공급자가 없으면 칸은 막고 까닭을 보인다. 루트 `cluster.read`가
// 없으면(공급자 목록을 읽지 못함) 그리지 않는다.
import { Lock } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Panel, ValueButton } from "@/composer/Panel";
import { defaultProvider, encryptionReady, useKeyProviders } from "@/encryption/model";
import { cn } from "@/lib/utils";
import { useBuilder } from "@/vmBuilder/context";
import { Picker } from "@/vmBuilder/Picker";

/** 칸 id(고르기 창 열림·초점 제목 `vb-encryption`) */
const SLOT = "encryption";

export function EncryptSlot() {
  const { t } = useTranslation();
  const b = useBuilder();
  const readable = b.ctx.perms.has("cluster.read");
  const providers = useKeyProviders(readable);
  if (!readable || b.s.base.kind === "template") {
    return null;
  }
  const list = providers.data ?? [];
  const ready = encryptionReady(b.ctx.nodes);
  const on = b.s.encryption !== undefined;
  // 강화 VM(계획 104)은 암호화를 잠근다 — 강화 스위치를 끄면 풀린다
  const locked = on && b.s.values.hardened;
  // 켤 수 없는 까닭(이미 켠 것은 끌 수 있게 막지 않는다)
  const blocked = !ready
    ? t("vmBuilder.encrypt.featureOff")
    : providers.isSuccess && list.length === 0
      ? t("vmBuilder.encrypt.noProvider")
      : null;
  const fallback = defaultProvider(list)?.name ?? "";
  const chosen = b.s.encryption?.provider || fallback;
  const label = t("vmBuilder.encrypt.slot");
  const value = on ? t("vmBuilder.encrypt.on") : t("vmBuilder.pic.off");
  const sub = on ? chosen : (blocked ?? t("vmBuilder.encrypt.offHint"));
  const put = (next: { provider: string } | undefined) => {
    b.set({ ...b.s, encryption: next });
    b.flash(SLOT);
  };
  return (
    <Panel
      label={label}
      headingId={`vb-${SLOT}`}
      icon={<Lock aria-hidden className="size-3.5" />}
      problems={[]}
      text={() => ""}
      open={b.selected === SLOT}
      flash={b.flashing === SLOT}
      data-vb={SLOT}
    >
      <Picker
        id={SLOT}
        title={label}
        trigger={
          <ValueButton
            label={`${label}: ${value} · ${sub}`}
            empty={!on}
            disabled={b.busy || (!on && blocked !== null)}
          >
            <span className={cn("truncate text-sm", on ? "font-medium" : "text-muted-foreground")}>
              {value}
            </span>
            <span className="truncate text-xs text-muted-foreground">{sub}</span>
          </ValueButton>
        }
      >
        <div className="flex flex-col gap-3" data-autofocus-first="">
          <div className="flex items-start gap-2">
            <Checkbox
              id="vb-encrypt"
              checked={on}
              disabled={(!on && blocked !== null) || locked}
              onCheckedChange={(v) => put(v === true ? { provider: "" } : undefined)}
            />
            <div className="flex flex-col gap-0.5">
              <Label htmlFor="vb-encrypt">{t("vmBuilder.encrypt.toggle")}</Label>
              <span className="text-xs text-muted-foreground">{t("vmBuilder.encrypt.hint")}</span>
            </div>
          </div>
          {on && list.length > 0 && (
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="vb-encrypt-provider">{t("encryption.provider")}</Label>
              <NativeSelect
                id="vb-encrypt-provider"
                className="w-full"
                value={chosen}
                onChange={(e) =>
                  // 기본 공급자를 고르면 비워 둔다(서버가 기본을 쓴다 — 요청 미리 보기도 `{}`)
                  put({ provider: e.target.value === fallback ? "" : e.target.value })
                }
              >
                {list.map((p) => (
                  <NativeSelectOption key={p.id} value={p.name}>
                    {p.spec.default ? t("encryption.providerDefault", { name: p.name }) : p.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </div>
          )}
          {blocked && <p className="text-xs text-muted-foreground">{blocked}</p>}
          {locked && (
            <p className="text-xs text-muted-foreground">{t("vmBuilder.hardened.locked")}</p>
          )}
          {providers.isSuccess && list.length === 0 && b.ctx.perms.has("cluster.admin") && (
            <Link to="/settings/key-providers" className="text-xs underline underline-offset-4">
              {t("vmBuilder.encrypt.openSettings")}
            </Link>
          )}
        </div>
      </Picker>
    </Panel>
  );
}
