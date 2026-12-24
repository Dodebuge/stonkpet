import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

// M0 test character. Must match HIT_RADIUS in src-tauri/src/motion.rs (fraction of window size).
const RADIUS = 0.4;
const SIZE = 128;

const canvas = document.querySelector<HTMLCanvasElement>("#pet")!;
const ctx = canvas.getContext("2d")!;
let cursorText = "";
let held = false;

function draw() {
  const dpr = window.devicePixelRatio;
  canvas.width = SIZE * dpr;
  canvas.height = SIZE * dpr;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, SIZE, SIZE);

  const c = SIZE / 2;
  ctx.fillStyle = held ? "#f6b26b" : "#ffd966";
  ctx.strokeStyle = "#5b4636";
  ctx.lineWidth = 3;
  ctx.beginPath();
  ctx.arc(c, c, SIZE * RADIUS, 0, Math.PI * 2);
  ctx.fill();
  ctx.stroke();

  ctx.fillStyle = "#5b4636";
  for (const dx of [-14, 14]) {
    ctx.beginPath();
    ctx.arc(c + dx, c - 8, 4, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.beginPath();
  ctx.arc(c, c + 6, 14, 0.15 * Math.PI, 0.85 * Math.PI);
  ctx.stroke();

  ctx.font = "9px sans-serif";
  ctx.textAlign = "center";
  ctx.fillText(cursorText, c, SIZE - 2);
}

canvas.addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  canvas.setPointerCapture(e.pointerId);
  held = true;
  draw();
  void invoke("drag_start");
});

const release = () => {
  if (!held) return;
  held = false;
  draw();
  void invoke("drag_end");
};
canvas.addEventListener("pointerup", release);
canvas.addEventListener("pointercancel", release);
window.addEventListener("blur", release);

void listen<[number, number]>("cursor", (e) => {
  cursorText = `${Math.round(e.payload[0])}, ${Math.round(e.payload[1])}`;
  draw();
});

draw();
// Window starts hidden to avoid the white flash; show it once the first frame is painted.
requestAnimationFrame(() => void invoke("pet_ready"));
