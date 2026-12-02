import { cn } from "cn";
import { useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDialog } from "@/components/ConfirmDialog";
import { focusBack } from "@/components/focusBack";
import { useSetupMode } from "@/components/setupMode";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { errorMessage } from "@/i18n/errors";

/**
 * 열 때 첫 입력 칸에 포커스를 준다. Radix는 첫 tabbable에 주는데, 이름표 옆 ⓘ(`data-info-button`)가 입력보다 앞에 있어
 * 그리로 가면 Enter가 도움말을 연다(계획 77-4 리뷰). ⓘ를 건너뛴 첫 tabbable이 없으면 Radix 기본대로 둔다.
 */
export function focusFirstInput(e: Event) {
  const root = e.currentTarget;
  if (!(root instanceof HTMLElement)) {
    return;
  }
  const first = [
    ...root.querySelectorAll<HTMLElement>(
      "input:not([type=hidden]), select, textarea, button, [href], [tabindex]",
    ),
  ].find(
    (el) =>
      !el.matches(":disabled, [tabindex='-1'], [data-info-button]") &&
      !el.closest("[hidden], [aria-hidden=true]"),
  );
  if (first) {
    e.preventDefault();
    first.focus();
  }
}

export interface FormProps {
  title: string;
  description?: string;
  submitLabel: string;
  destructive?: boolean;
  /** 보낼 것이 없으면(바뀐 것이 없으면) 보내기 버튼을 막는다. */
  submitDisabled?: boolean;
  /** 닫으면 포커스를 돌려줄 곳. 메뉴에서 열면 메뉴 항목이 사라지므로 메뉴 버튼을 준다. */
  returnFocus?: RefObject<HTMLElement | null>;
  /** 대화상자 상자의 클래스(입력이 많은 창의 너비) */
  className?: string;
  onClose(): void;
  /** 보낸다. 입력 오류로 보내지 않았으면 false를 돌려준다(열어 둔다). 실패하면 던진다. */
  onSubmit(): Promise<boolean | void>;
  children: React.ReactNode;
}

/**
 * 폼 그릇(대화상자 `FormDialog`·옆 서랍 `CreateSheet`)이 함께 쓰는 보내기: 보내는 동안 `busy`, 같은 틱의 두 번째 제출은
 * 버리고, 실패하면 서버의 오류 글을 `error`에 둔다. 처음 설정 도우미가 연 폼(`?setup=`)은 닫을 때 도우미로 돌아간다.
 */
export function useFormSubmit({ onClose, onSubmit }: Pick<FormProps, "onClose" | "onSubmit">) {
  const { t } = useTranslation();
  const setup = useSetupMode();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // busy는 다음 그리기 뒤에야 버튼을 막으므로 같은 틱의 두 번째 제출은 이것으로 막는다.
  const inFlight = useRef(false);

  // 바뀐 폼을 Esc·바깥 누름으로 닫으려 하면 묻는다(계획 85 — 입력을 실수로 잃지 않게). "취소" 단추는 묻지 않는다.
  const dirty = useRef(false);
  const [asking, setAsking] = useState(false);

  const close = () => {
    onClose();
    setup?.finish(false);
  };

  /** 끌어 놓기로 든 채 누른 Esc는 들기 취소다(조건 빌더) — 그릇을 닫지 않는다 */
  const guard = (e: Event) => {
    if (document.documentElement.hasAttribute("data-dnd-held")) {
      e.preventDefault();
    }
  };

  /**
   * 그릇이 닫히려 한다(Esc·바깥 누름·오른쪽 위 ×): 보내는 중이면 그대로, 바뀐 폼이면 닫지 않고 묻는다. "취소" 단추는 `close`를
   * 바로 부른다(묻지 않는다).
   */
  const requestClose = () => {
    if (inFlight.current) {
      return;
    }
    if (dirty.current) {
      setAsking(true);
    } else {
      close();
    }
  };

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (inFlight.current) {
      return;
    }
    const form = e.currentTarget as HTMLElement;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      if ((await onSubmit()) !== false) {
        onClose();
        setup?.finish(true);
      } else {
        // 입력 오류로 보내지 않았다 — 오류가 그려진 뒤 첫 틀린 칸으로 간다(긴 폼에서 오류가 화면 밖에 있어도)
        setTimeout(() => form.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus());
      }
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }
  const discard = (
    <ConfirmDialog
      open={asking}
      onOpenChange={setAsking}
      title={t("forms.discardTitle")}
      description={t("forms.discardDescription")}
      confirmLabel={t("forms.discard")}
      onConfirm={async () => close()}
    />
  );
  return {
    setup,
    busy,
    error,
    close,
    submit,
    /** `<form>`에: 입력이 바뀌었는지 본다 */
    track: { onChange: () => void (dirty.current = true) },
    /** 그릇의 `onEscapeKeyDown`에 */
    guard,
    /** 그릇의 `onOpenChange(false)`에 */
    requestClose,
    /** "버릴까요?" 확인(그릇 안 어디에나 그린다) */
    discard,
  };
}

/** 처음 설정 도우미가 연 폼의 머리(단계 이름·진행 막대) */
export function SetupBanner({ setup }: { setup: NonNullable<ReturnType<typeof useSetupMode>> }) {
  const { t } = useTranslation();
  return (
    <div data-setup-mode className="flex flex-col gap-1.5">
      <p className="text-xs font-medium text-brand-fg">
        {t("setupMode.banner", {
          index: setup.index,
          total: setup.total,
          name: t(`setupMode.steps.${setup.step}`),
        })}
      </p>
      <div aria-hidden className="h-1 overflow-hidden rounded-full bg-alloc-track">
        <div
          className="h-full bg-brand"
          style={{ width: `${(setup.index / setup.total) * 100}%` }}
        />
      </div>
      <p className="text-xs text-muted-foreground">{t("setupMode.hint")}</p>
    </div>
  );
}

/**
 * 대화상자 하나의 폼. 연 쪽은 열 때만 그리고(`{open && <FormDialog ... />}`) 닫으면 지우므로 입력이 매번
 * 새로 시작한다. 보내는 동안은 입력과 닫기를 막고, 실패하면 서버의 오류를 폼 위에 보여 준다. 처음 설정 도우미가 연
 * 대화상자(`?setup=`, 계획 80-8)는 제목 위에 단계를 보이고, 만들면 도우미로 돌아간다. 칸이 4개를 넘거나 안에서 스크롤이
 * 생기면 같은 props의 옆 서랍 `CreateSheet`를 쓴다(계획 85 틀 T3).
 */
export function FormDialog({
  title,
  description,
  submitLabel,
  destructive = false,
  submitDisabled = false,
  returnFocus,
  className,
  onClose,
  onSubmit,
  children,
}: FormProps) {
  const { t } = useTranslation();
  const { setup, busy, error, close, submit, track, guard, requestClose, discard } = useFormSubmit({
    onClose,
    onSubmit,
  });

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && requestClose()}>
      <DialogContent
        // 머리·바닥은 그대로 두고 입력만 스크롤한다 — 상자(90svh)와 안쪽이 함께 스크롤하면 막대가 둘이 된다
        className={cn("flex flex-col overflow-hidden", className)}
        {...(description ? {} : { "aria-describedby": undefined })}
        onCloseAutoFocus={(e) => focusBack(e, returnFocus)}
        onOpenAutoFocus={(e) => focusFirstInput(e)}
        // 끌어 놓기로 든 채 누른 Esc는 들기 취소(계획 82 조건 빌더), 바뀐 폼이면 버릴지 묻는다.
        onEscapeKeyDown={guard}
      >
        <form
          noValidate
          onSubmit={(e) => void submit(e)}
          {...track}
          className="flex min-h-0 flex-1 flex-col gap-4"
        >
          <DialogHeader>
            {setup && <SetupBanner setup={setup} />}
            <DialogTitle>{title}</DialogTitle>
            {description && <DialogDescription>{description}</DialogDescription>}
          </DialogHeader>
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
          <div
            data-slot="form-dialog-body"
            // 끌어 놓기가 가장자리에서 이 본문을 스크롤한다(계획 82 조건 빌더).
            data-dnd-scroll=""
            className="-mx-4 -my-1 min-h-0 flex-1 overflow-y-auto px-4 py-1"
          >
            <fieldset disabled={busy} className="flex min-w-0 flex-col gap-4">
              {children}
            </fieldset>
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={close}>
              {t("common.cancel")}
            </Button>
            <Button
              type="submit"
              variant={destructive ? "destructive" : "default"}
              disabled={busy || submitDisabled}
            >
              {submitLabel}
            </Button>
          </DialogFooter>
        </form>
        {discard}
      </DialogContent>
    </Dialog>
  );
}
