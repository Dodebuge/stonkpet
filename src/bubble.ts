/**
 * 말풍선 창. Rust가 서식을 맞춘 문자열을 보내면 그대로 표시한다.
 * 창은 항상 떠 있고(투명, 클릭 통과) 내용만 숨기거나 보여 준다. 창을 매번 띄우면
 * 사용자가 쓰던 창의 포커스를 빼앗을 수 있기 때문이다.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface Bubble {
  lines: string[];
  percent: string | null;
  color: string | null;
}

const box = document.querySelector<HTMLElement>("#bubble")!;
const lines = document.querySelector<HTMLElement>("#lines")!;
const percent = document.querySelector<HTMLElement>("#percent")!;

await listen<Bubble | null>("bubble", ({ payload }) => {
  box.hidden = payload === null;
  if (!payload) return;
  lines.replaceChildren(
    ...payload.lines.map((text) => {
      const div = document.createElement("div");
      div.textContent = text;
      return div;
    }),
  );
  percent.textContent = payload.percent ?? "";
  percent.className = payload.color ?? "";
});
await invoke("bubble_ready");
