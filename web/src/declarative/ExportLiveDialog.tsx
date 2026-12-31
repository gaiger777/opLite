import { useState } from "react";
import { useTranslation } from "react-i18next";

import { FormDialog } from "@/components/FormDialog";
import { saveText } from "@/declarative/api";
import { docKey, withoutOwner } from "@/declarative/documents";
import { LivePicker, useLiveDocuments } from "@/declarative/LivePicker";
import { toYaml } from "@/declarative/toYaml";

/** 목록 화면의 "YAML로 내보내기": 현재 설정에서 고른 리소스를 YAML 파일 하나로 내려받는다. */
export function ExportLiveDialog({ onClose }: { onClose(): void }) {
  const { t } = useTranslation();
  const docs = useLiveDocuments();
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set());
  return (
    <FormDialog
      size="xl"
      title={t("configMenu.yaml")}
      description={t("declarative.export.pickHint")}
      submitLabel={t("declarative.export.downloadCount", { count: chosen.size })}
      submitDisabled={chosen.size === 0}
      dirty={false}
      onClose={onClose}
      onSubmit={async () => {
        const picked = (docs.data ?? []).filter((d) => chosen.has(docKey(d)));
        saveText("orbivisor.yaml", toYaml(picked.map(withoutOwner)));
      }}
    >
      <LivePicker chosen={chosen} onChange={setChosen} />
    </FormDialog>
  );
}
