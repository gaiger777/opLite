import * as React from "react"
import { cn } from "cn"
import { CheckIcon, ChevronDownIcon } from "lucide-react"
import { Popover as PopoverPrimitive } from "radix-ui"

type NativeSelectProps = Omit<React.ComponentProps<"select">, "size"> & {
  size?: "sm" | "default"
}

type Item =
  | { kind: "group"; id: string; label: string }
  | {
      kind: "option"
      id: string
      /** select.options 안의 자리 — 같은 value가 둘이어도 정확히 고른다 */
      index: number
      label: string
      disabled: boolean
      group?: string
    }
type OptionItem = Extract<Item, { kind: "option" }>

/** 펼칠 때 진짜 select의 옵션을 읽는다 — 자식이 어떤 모양(map·조각·optgroup)이든 같다. */
function readItems(select: HTMLSelectElement, base: string): Item[] {
  const items: Item[] = []
  let index = 0
  const push = (o: HTMLOptionElement, groupDisabled: boolean, group?: string) => {
    items.push({
      kind: "option",
      id: `${base}-o${index}`,
      index,
      label: o.label || o.text,
      disabled: o.disabled || groupDisabled,
      group,
    })
    index++
  }
  for (const child of Array.from(select.children)) {
    if (child instanceof HTMLOptionElement) {
      push(child, false)
    } else if (child instanceof HTMLOptGroupElement) {
      const id = `${base}-g${items.length}`
      items.push({ kind: "group", id, label: child.label })
      for (const o of Array.from(child.children)) {
        if (o instanceof HTMLOptionElement) push(o, child.disabled, id)
      }
    }
  }
  return items
}

/** select 값을 바꾸고 사용자가 고른 것처럼 input·change를 보낸다(React onChange·폼·react-hook-form 그대로). */
function commit(select: HTMLSelectElement, index: number) {
  if (select.selectedIndex === index) return
  select.selectedIndex = index
  select.dispatchEvent(new Event("input", { bubbles: true }))
  select.dispatchEvent(new Event("change", { bubbles: true }))
}

const OPEN_KEYS = new Set(["ArrowDown", "ArrowUp", "Enter", " ", "F4"])

/**
 * 진짜 `<select>`를 트리거로 그대로 두고(값·name·required·폼 제출·이름표·시험의 selectOptions가 그대로),
 * 마우스·키보드로 펼치면 OS 목록 대신 카드 모양 목록(WAI-ARIA listbox)을 띄운다. 손가락으로 누르면 휴대폰의
 * 기본 선택기를 쓴다.
 */
function NativeSelect({
  className,
  size = "default",
  ref,
  onChange,
  onKeyDown,
  onMouseDown,
  onPointerDown,
  ...props
}: NativeSelectProps) {
  const selectRef = React.useRef<HTMLSelectElement | null>(null)
  const listRef = React.useRef<HTMLDivElement | null>(null)
  const pointerType = React.useRef("mouse")
  const closedOutside = React.useRef(false)
  const typeahead = React.useRef({ text: "", at: 0 })
  const base = React.useId()
  const listId = `${base}-list`
  const [open, setOpen] = React.useState(false)
  const [items, setItems] = React.useState<Item[]>([])
  const [active, setActive] = React.useState(-1)
  const [selected, setSelected] = React.useState(-1)
  const [label, setLabel] = React.useState<string | undefined>()

  const setRefs = React.useCallback(
    (el: HTMLSelectElement | null) => {
      selectRef.current = el
      if (typeof ref === "function") ref(el)
      else if (ref) ref.current = el
    },
    [ref]
  )

  const options = items.filter((i): i is OptionItem => i.kind === "option")
  const enabled = options.filter((o) => !o.disabled)

  function show() {
    const select = selectRef.current
    if (!select || select.matches(":disabled")) return
    const next = readItems(select, base)
    const opts = next.filter((i): i is OptionItem => i.kind === "option")
    const current = opts.find((o) => o.index === select.selectedIndex)
    setItems(next)
    setSelected(select.selectedIndex)
    setLabel(labelOf(select))
    setActive(
      current && !current.disabled
        ? current.index
        : (opts.find((o) => !o.disabled)?.index ?? -1)
    )
    typeahead.current = { text: "", at: 0 }
    setOpen(true)
  }

  function close() {
    setOpen(false)
  }

  function choose(index: number) {
    const select = selectRef.current
    const o = options.find((x) => x.index === index)
    if (!select || !o || o.disabled) return
    close()
    commit(select, index)
  }

  function move(to: OptionItem | undefined) {
    if (to) setActive(to.index)
  }

  function onListKeyDown(e: React.KeyboardEvent) {
    const at = enabled.findIndex((o) => o.index === active)
    switch (e.key) {
      case "ArrowDown":
        move(enabled[Math.min(at + 1, enabled.length - 1)])
        break
      case "ArrowUp":
        move(enabled[at < 0 ? 0 : Math.max(at - 1, 0)])
        break
      case "Home":
      case "PageUp":
        move(enabled[0])
        break
      case "End":
      case "PageDown":
        move(enabled[enabled.length - 1])
        break
      case "Enter":
        choose(active)
        break
      case "Tab":
        close()
        break
      case " ":
        if (typeahead.current.text === "" || e.timeStamp - typeahead.current.at > 500) {
          choose(active)
          break
        }
        findByText(e.key, e.timeStamp)
        break
      default:
        if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
          findByText(e.key, e.timeStamp)
          break
        }
        return
    }
    e.preventDefault()
  }

  /** 글자를 치면 그 글자로 시작하는 다음 옵션으로(0.5초 안에 이어 치면 낱말로) */
  function findByText(ch: string, now: number) {
    const t = typeahead.current
    t.text = now - t.at > 500 ? ch : t.text + ch
    t.at = now
    const q = t.text.toLocaleLowerCase()
    const same = [...q].every((c) => c === q[0])
    const at = enabled.findIndex((o) => o.index === active)
    const order = [...enabled.slice(at + 1), ...enabled.slice(0, at + 1)]
    const hit =
      order.find((o) => o.label.toLocaleLowerCase().startsWith(q)) ??
      (same ? order.find((o) => o.label.toLocaleLowerCase().startsWith(ch.toLocaleLowerCase())) : undefined)
    move(hit)
  }

  React.useEffect(() => {
    if (!open || active < 0) return
    document
      .getElementById(`${base}-o${active}`)
      ?.scrollIntoView?.({ block: "nearest" })
  }, [open, active, base])

  return (
    <PopoverPrimitive.Root open={open} onOpenChange={(o) => !o && close()}>
      <PopoverPrimitive.Anchor asChild>
        <div
          className={cn(
            "group/native-select relative w-fit has-[select:disabled]:opacity-50",
            className
          )}
          data-slot="native-select-wrapper"
          data-size={size}
          data-open={open ? "" : undefined}
        >
          <select
            ref={setRefs}
            data-slot="native-select"
            data-size={size}
            aria-haspopup="listbox"
            aria-expanded={open}
            aria-controls={open ? listId : undefined}
            className="h-(--control-h) w-full min-w-0 cursor-pointer appearance-none truncate rounded-lg border border-input bg-transparent py-1 pr-8 pl-2.5 text-sm shadow-xs transition-[color,background-color,border-color,box-shadow] outline-none select-none hover:border-ring/60 hover:bg-accent/40 focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:cursor-not-allowed aria-expanded:border-ring aria-expanded:ring-3 aria-expanded:ring-ring/30 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 data-[size=sm]:h-7 data-[size=sm]:rounded-[min(var(--radius-md),10px)] data-[size=sm]:py-0.5 dark:bg-input/30 dark:shadow-none dark:hover:bg-input/50 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40"
            onPointerDown={(e) => {
              pointerType.current = e.pointerType
              onPointerDown?.(e)
            }}
            onMouseDown={(e) => {
              onMouseDown?.(e)
              // 손가락이면 휴대폰의 기본 선택기가 낫다
              if (e.defaultPrevented || e.button !== 0 || pointerType.current === "touch") return
              e.preventDefault()
              e.currentTarget.focus()
              if (open) close()
              else show()
            }}
            onKeyDown={(e) => {
              onKeyDown?.(e)
              if (e.defaultPrevented) return
              // ⌘/Ctrl+Enter는 폼의 것(만들기 단축키)이라 열지 않는다
              if (OPEN_KEYS.has(e.key) && !e.metaKey && !e.ctrlKey) {
                e.preventDefault()
                show()
              }
            }}
            onChange={(e) => {
              if (open) close()
              onChange?.(e)
            }}
            {...props}
          />
          <ChevronDownIcon
            className="pointer-events-none absolute top-1/2 right-2.5 size-4 -translate-y-1/2 text-muted-foreground transition-transform duration-150 select-none group-data-open/native-select:rotate-180"
            aria-hidden="true"
            data-slot="native-select-icon"
          />
        </div>
      </PopoverPrimitive.Anchor>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          ref={listRef}
          id={listId}
          role="listbox"
          aria-label={label}
          aria-activedescendant={active >= 0 ? `${base}-o${active}` : undefined}
          data-slot="native-select-content"
          align="start"
          sideOffset={4}
          collisionPadding={8}
          onOpenAutoFocus={(e) => {
            e.preventDefault()
            listRef.current?.focus()
          }}
          onCloseAutoFocus={(e) => {
            e.preventDefault()
            // 바깥을 마우스로 눌러 닫았으면 포커스를 돌리지 않는다(테가 남았다) — 키보드·고르기로 닫으면 칸으로 돌린다
            if (!closedOutside.current) selectRef.current?.focus()
            else selectRef.current?.blur()
            closedOutside.current = false
          }}
          onPointerDownOutside={(e) => {
            closedOutside.current = e.target !== selectRef.current
          }}
          onInteractOutside={(e) => {
            // 트리거를 다시 누르면 onMouseDown이 닫는다(여기서 닫으면 곧바로 다시 열린다)
            if (e.target === selectRef.current) e.preventDefault()
          }}
          onKeyDown={onListKeyDown}
          // 대화상자의 스크롤 잠금이 목록의 휠·손가락 스크롤까지 막지 않게
          onWheel={(e) => e.stopPropagation()}
          onTouchMove={(e) => e.stopPropagation()}
          className="z-50 flex max-h-[min(20rem,var(--radix-popover-content-available-height))] w-max max-w-[min(28rem,var(--radix-popover-content-available-width))] min-w-(--radix-popover-trigger-width) origin-(--radix-popover-content-transform-origin) flex-col overflow-x-hidden overflow-y-auto overscroll-contain rounded-lg bg-popover p-1 text-sm text-popover-foreground shadow-md ring-1 ring-foreground/10 outline-hidden duration-100 data-[side=bottom]:slide-in-from-top-2 data-[side=top]:slide-in-from-bottom-2 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95"
        >
            {renderItems(items, (o) => (
              <div
                key={o.id}
                id={o.id}
                role="option"
                aria-selected={o.index === selected}
                aria-disabled={o.disabled || undefined}
                data-active={o.index === active ? "" : undefined}
                data-disabled={o.disabled ? "" : undefined}
                onPointerMove={() => !o.disabled && o.index !== active && setActive(o.index)}
                onClick={() => choose(o.index)}
                className="relative flex min-h-8 cursor-default items-center rounded-md py-1.5 pr-8 pl-2 text-sm select-none data-active:bg-accent data-active:text-accent-foreground data-disabled:cursor-not-allowed data-disabled:opacity-50 aria-selected:font-medium"
              >
                <span className="truncate">{o.label}</span>
                {o.index === selected && (
                  <CheckIcon
                    aria-hidden="true"
                    className="absolute right-2 size-4 text-brand-fg"
                  />
                )}
              </div>
            ))}
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  )
}

function labelOf(select: HTMLSelectElement | null): string | undefined {
  if (!select) return undefined
  const byAttr = select.getAttribute("aria-label")
  if (byAttr) return byAttr
  const ids = select.getAttribute("aria-labelledby")
  if (ids) {
    return ids
      .split(/\s+/)
      .map((id) => document.getElementById(id)?.textContent?.trim() ?? "")
      .join(" ")
  }
  return select.labels?.[0]?.textContent?.trim() || undefined
}

function renderItems(
  items: Item[],
  option: (o: OptionItem) => React.ReactNode
): React.ReactNode[] {
  const out: React.ReactNode[] = []
  for (const it of items) {
    if (it.kind === "group") {
      const members = items.filter(
        (o): o is OptionItem => o.kind === "option" && o.group === it.id
      )
      out.push(
        <div
          key={it.id}
          role="group"
          aria-labelledby={it.id}
          className="not-first:mt-1 not-first:border-t not-first:pt-1"
        >
          <div
            id={it.id}
            className="px-2 pt-1 pb-1 text-xs font-medium text-muted-foreground"
          >
            {it.label}
          </div>
          {members.map(option)}
        </div>
      )
    } else if (!it.group) {
      out.push(option(it))
    }
  }
  return out
}

function NativeSelectOption({
  className,
  ...props
}: React.ComponentProps<"option">) {
  return (
    <option
      data-slot="native-select-option"
      className={cn("bg-[Canvas] text-[CanvasText]", className)}
      {...props}
    />
  )
}

function NativeSelectOptGroup({
  className,
  ...props
}: React.ComponentProps<"optgroup">) {
  return (
    <optgroup
      data-slot="native-select-optgroup"
      className={cn("bg-[Canvas] text-[CanvasText]", className)}
      {...props}
    />
  )
}

export { NativeSelect, NativeSelectOptGroup, NativeSelectOption }
