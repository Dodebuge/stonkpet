/**
 * 캐릭터 창. Rust가 보낸 `View`를 캔버스에 재생하고, 마우스 누름과 놓음만 돌려준다.
 * 창 이동, 상태 판단, 클릭 통과는 모두 Rust가 한다 (설계서 6장 "역할 분담").
 */
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { drawBalloon, drawBuiltin } from "./builtin";
import type { View } from "./view";

const canvas = document.querySelector<HTMLCanvasElement>("#pet")!;
const ctx = canvas.getContext("2d")!;

/** 이미지 번호별로 불러온 그림. 번호는 이미지를 다시 읽을 때마다 새로 매겨진다. */
const cache = new Map<string, Promise<HTMLImageElement>>();

let view: View | undefined;
let images: HTMLImageElement[] = [];
let startedAt = 0;
let timer = 0;

function load(id: string): Promise<HTMLImageElement> {
  let image = cache.get(id);
  if (!image) {
    const el = new Image();
    el.src = convertFileSrc(id, "petimg");
    image = el.decode().then(() => el);
    cache.set(id, image);
  }
  return image;
}

let latest = 0;

/** 새 그림이 모두 준비된 다음에 바꿔서 중간에 빈 화면이 보이지 않게 한다. */
async function show(next: View) {
  const order = ++latest;
  let loaded: HTMLImageElement[] = [];
  if (next.frames.length > 0) {
    const generation = next.frames[0].split("-")[0];
    for (const id of cache.keys()) if (id.split("-")[0] !== generation) cache.delete(id);
    try {
      loaded = await Promise.all(next.frames.map(load));
    } catch {
      for (const id of next.frames) cache.delete(id); // 내장 그림으로 대신한다
    }
    if (order !== latest) return;
  }
  const sameClip = view?.behavior === next.behavior && view.frames.join() === next.frames.join();
  view = next;
  images = loaded;
  if (!sameClip) startedAt = performance.now();
  render();
}

/** 지금 보여 줄 장과 다음 장까지 남은 시간(밀리초). */
function currentFrame(v: View, elapsed: number): [number, number] {
  const total = v.delays.reduce((a, b) => a + b, 0);
  if (v.once && elapsed >= total) return [v.delays.length - 1, 1000];
  let left = elapsed % total;
  for (let i = 0; i < v.delays.length; i++) {
    if (left < v.delays[i]) return [i, v.delays[i] - left];
    left -= v.delays[i];
  }
  return [0, v.delays[0]];
}

function render() {
  clearTimeout(timer);
  if (!view) return;
  const size = window.innerWidth;
  const pixels = Math.round(size * window.devicePixelRatio);
  if (canvas.width !== pixels) canvas.width = canvas.height = pixels;
  const elapsed = performance.now() - startedAt;
  const t = elapsed / 1000;
  ctx.setTransform(pixels / 128, 0, 0, pixels / 128, 0, 0);
  ctx.clearRect(0, 0, 128, 128);

  let wait: number;
  if (images.length > 0) {
    const [index, left] = currentFrame(view, elapsed);
    drawImage(images[index], view, t);
    wait = left;
  } else {
    drawBuiltin(ctx, view, t);
    // 임시 그림은 떨거나 튈 때만 자주 그린다.
    wait = view.behavior === "sleep" || view.mood === "calm" || view.mood === "patient" ? 120 : 60;
  }
  if (view.balloon) {
    drawBalloon(ctx, view.dream, t);
    wait = Math.min(wait, 120);
  }
  if (view.bob) wait = Math.min(wait, 33);
  timer = window.setTimeout(render, Math.max(wait, 10));
}

/** 정사각형 창의 아래쪽 가운데에 맞춘다. Rust의 `Mask::add`와 같은 배치다. */
function drawImage(image: HTMLImageElement, v: View, t: number) {
  const scale = 128 / Math.max(image.naturalWidth, image.naturalHeight);
  const w = image.naturalWidth * scale;
  const h = image.naturalHeight * scale;
  const lift = v.bob ? Math.abs(Math.sin(t * 8)) * 5 : 0;
  ctx.save();
  if (v.flip) {
    ctx.translate(128, 0);
    ctx.scale(-1, 1);
  }
  ctx.drawImage(image, (128 - w) / 2, 128 - h - lift, w, h);
  ctx.restore();
}

let held = false;
canvas.addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  canvas.setPointerCapture(e.pointerId);
  held = true;
  void invoke("drag_start");
});
const release = () => {
  if (!held) return;
  held = false;
  void invoke("drag_end");
};
canvas.addEventListener("pointerup", release);
canvas.addEventListener("pointercancel", release);
window.addEventListener("blur", release);
window.addEventListener("resize", render);
window.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  void invoke("pet_menu");
});

// 전역 `listen`은 다른 캐릭터 창에 보낸 것까지 받으므로 이 창에 온 것만 듣는다.
await getCurrentWebviewWindow().listen<View>("view", (e) => void show(e.payload));
if (latest === 0) await show(await invoke<View>("pet_view"));
// 숨긴 창에서는 requestAnimationFrame이 멈출 수 있으므로 그린 직후 바로 표시를 요청한다.
await invoke("pet_ready");
