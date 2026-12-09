/** 서버의 리소스 이름 규칙: 소문자·숫자·`-`, 63자까지, `-`로 시작하거나 끝나지 않는다. */
const NAME = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * 서버의 리소스 이름 규칙에 맞는지. id(UUID)처럼 보이는 이름은 id와 헷갈리므로 받지 않는다. 첫 화면(VM ⋯ 메뉴의 스냅샷)도
 * 쓰므로 VM 폼(`vms/form`)과 떼어 둔다.
 */
export function validName(name: string): boolean {
  return NAME.test(name) && !UUID.test(name);
}
