import { useQueryClient } from "@tanstack/react-query";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { ALERTS_KEY } from "@/alerts/alerts";
import {
  MAX_SILENCE_HOURS,
  SILENCE_PRESETS,
  SILENCES_KEY,
  type SilenceDraft,
  silenceBody,
} from "@/alerts/silences";
import { call, useApi } from "@/api/client";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { errorMessage } from "@/i18n/errors";

/**
 * 무음 만들기(계획 111-2). `draft`가 고른 규칙·대상(경보 줄의 "무음…")이나 빈 것(무음 탭의 "새 무음" — 모든 경보)을 받는다.
 * 길이는 1시간·4시간·1일·직접(시간), 까닭은 반드시.
 */
export function SilenceDialog({ draft, onClose }: { draft: SilenceDraft; onClose(): void }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const [name, setName] = useState(draft.name);
  const [preset, setPreset] = useState<string>("1h");
  const [hours, setHours] = useState("8");
  const [comment, setComment] = useState(draft.comment);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ids = { name: useId(), hours: useId(), comment: useId() };
  const length =
    preset === "custom"
      ? Number(hours)
      : (SILENCE_PRESETS.find((p) => p.id === preset)?.ms ?? 0) / 3_600_000;
  const lengthOk = Number.isFinite(length) && length > 0 && length <= MAX_SILENCE_HOURS;
  const ready = name.trim() !== "" && comment.trim() !== "" && lengthOk && !busy;
  const scope = [
    draft.rule
      ? t("alerts.silences.scopeRule", { rule: draft.rule })
      : t("alerts.silences.anyRule"),
    draft.subject
      ? t("alerts.silences.scopeSubject", { subject: draft.subject })
      : t("alerts.silences.anySubject"),
  ].join(" · ");

  async function save() {
    setBusy(true);
    setError(null);
    try {
      await call(
        api.POST("/alert-silences", {
          body: silenceBody({ ...draft, name: name.trim(), hours: length, comment }, Date.now()),
        }),
      );
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: SILENCES_KEY }),
        queryClient.invalidateQueries({ queryKey: ALERTS_KEY }),
      ]);
      toast.success(t("alerts.silences.created", { name: name.trim() }));
      onClose();
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("alerts.silences.createTitle")}</DialogTitle>
          <DialogDescription>{t("alerts.silences.createHelp")}</DialogDescription>
        </DialogHeader>
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (ready) {
              void save();
            }
          }}
        >
          <p className="text-sm" data-scope="">
            {scope}
          </p>
          <div className="flex flex-col gap-1">
            <Label htmlFor={ids.name}>{t("alerts.silences.name")}</Label>
            <Input id={ids.name} value={name} onChange={(e) => setName(e.target.value)} />
          </div>
          <fieldset className="flex flex-col gap-1">
            <legend className="text-sm font-medium">{t("alerts.silences.length")}</legend>
            <div className="flex flex-wrap gap-2">
              {[...SILENCE_PRESETS.map((p) => p.id), "custom"].map((id) => (
                <Button
                  key={id}
                  type="button"
                  size="sm"
                  variant={preset === id ? "default" : "outline"}
                  aria-pressed={preset === id}
                  onClick={() => setPreset(id)}
                >
                  {t(`alerts.silences.preset.${id}`)}
                </Button>
              ))}
            </div>
            {preset === "custom" && (
              <div className="mt-1 flex items-center gap-2">
                <Input
                  id={ids.hours}
                  type="number"
                  min={1}
                  max={MAX_SILENCE_HOURS}
                  className="w-24"
                  value={hours}
                  aria-invalid={!lengthOk}
                  onChange={(e) => setHours(e.target.value)}
                />
                <Label htmlFor={ids.hours}>{t("alerts.silences.hours")}</Label>
              </div>
            )}
          </fieldset>
          <div className="flex flex-col gap-1">
            <Label htmlFor={ids.comment}>{t("alerts.silences.comment")}</Label>
            <Input
              id={ids.comment}
              value={comment}
              maxLength={512}
              placeholder={t("alerts.silences.commentPlaceholder")}
              onChange={(e) => setComment(e.target.value)}
            />
          </div>
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={!ready}>
              {t("alerts.silences.create")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
