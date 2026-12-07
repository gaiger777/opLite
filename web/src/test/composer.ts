// 작성기 시험 도우미(만들기 개편 설계 §15): 패널을 눌러 고르기 창 열기, 창에서 하나 고르기, 칸 채우기, 만들기. 흐름 단계(CX-3~)의
// 시험이 같은 손짓을 쓴다.
import { screen, within } from "@testing-library/react";
import type userEvent from "@testing-library/user-event";

type User = ReturnType<typeof userEvent.setup>;

const starts = (name: string | RegExp) =>
  typeof name === "string" ? new RegExp(`^${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`) : name;

/** 이름이 `title`로 시작하는 패널 값 단추를 눌러 그 고르기 창(대화상자)을 돌려준다. */
export async function openPanel(user: User, title: string | RegExp): Promise<HTMLElement> {
  await user.click(screen.getByRole("button", { name: starts(title) }));
  return screen.findByRole("dialog", { name: starts(title) });
}

/** 창(`dialog`)에서 이름이 `name`으로 시작하는 항목을 누른다. */
export async function choose(user: User, dialog: HTMLElement, name: string | RegExp) {
  await user.click(within(dialog).getByRole("option", { name: starts(name) }));
}

/** 이름표 `label`인 칸을 비우고 `value`를 친다(`within`이 있으면 그 안에서). */
export async function fillIn(
  user: User,
  label: string | RegExp,
  value: string,
  inside?: HTMLElement,
) {
  const field = (inside ? within(inside) : screen).getByLabelText(label);
  await user.clear(field);
  if (value) {
    await user.type(field, value);
  }
}

/** 만들기 단추를 누른다. */
export async function create(user: User) {
  await user.click(screen.getByRole("button", { name: /^(Create|Creating…)$/ }));
}
