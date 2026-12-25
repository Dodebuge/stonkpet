/**
 * 내장 임시 그림 (설계서 4.3). 이미지가 없을 때 원과 간단한 표정을 코드로 그린다.
 * 좌표는 128×128 기준이며 `pet.ts`가 창 크기에 맞춰 확대한다. `t`는 초 단위 시각.
 */
import type { View } from "./view";

/** 창 크기 대비 반지름. `src-tauri/src/images.rs`의 BUILTIN_RADIUS와 같아야 한다. */
const RADIUS = 0.4;
const C = 64;
const LINE = "#5b4636";

/** 기분별 몸 색, 입 모양(1 웃음 ~ -1 찡그림), 떨림과 튀는 크기(픽셀). */
const LOOK: Record<View["mood"], { color: string; mouth: number; shake: number; bounce: number }> = {
  frenzy: { color: "#ff8a65", mouth: 1, shake: 2, bounce: 7 },
  joy: { color: "#ffd54f", mouth: 1, shake: 0, bounce: 5 },
  healthy: { color: "#aed581", mouth: 0.7, shake: 0, bounce: 2 },
  calm: { color: "#ffe9a8", mouth: 0.3, shake: 0, bounce: 1 },
  gloomy: { color: "#90a4d4", mouth: -0.6, shake: 0, bounce: 1 },
  scream: { color: "#ce93d8", mouth: -1, shake: 3, bounce: 0 },
  patient: { color: "#cfd8c0", mouth: -0.4, shake: 0, bounce: 0 },
};

export function drawBuiltin(ctx: CanvasRenderingContext2D, view: View, t: number) {
  const { behavior, mood } = view;
  const look = LOOK[mood];
  const asleep = behavior === "sleep";
  const nightmare = asleep && view.dream === "nightmare";
  const color = asleep ? "#b9c4de" : behavior === "confused" ? "#d7ccc8" : look.color;
  const awakeStill = behavior === "idle" || behavior === "walk";
  const shake = nightmare ? 1.5 : awakeStill ? look.shake : 0;
  const bounce = awakeStill ? look.bounce * Math.abs(Math.sin(t * 5)) : 0;

  ctx.save();
  ctx.translate(C + Math.sin(t * 45) * shake, C - bounce);
  if (mood === "patient" && awakeStill) ctx.rotate(-Math.PI / 2.4);
  if (behavior === "drag") ctx.rotate(Math.sin(t * 8) * 0.15);

  ctx.fillStyle = color;
  ctx.strokeStyle = LINE;
  ctx.lineWidth = 3;
  ctx.beginPath();
  ctx.arc(0, 0, 128 * RADIUS - 4, 0, Math.PI * 2);
  ctx.fill();
  ctx.stroke();

  // 바라보는 방향으로 얼굴을 조금 옮긴다.
  ctx.translate(awakeStill ? (view.flip ? -7 : 7) : 0, 0);
  drawEyes(ctx, view, t);
  drawMouth(ctx, behavior, asleep ? (nightmare ? -0.7 : view.dream === "happy" ? 0.9 : 0.2) : look.mouth, mood);
  if (mood === "patient" && !asleep) drawBandage(ctx);
  if (nightmare) drawSweat(ctx, t);
  ctx.restore();

  ctx.fillStyle = LINE;
  ctx.textAlign = "center";
  if (behavior === "confused") {
    ctx.font = "bold 26px sans-serif";
    ctx.fillText("?", 112, 30 + Math.sin(t * 4) * 3);
  }
  // 어떤 배경에서도 읽히도록 흰 테두리를 두른다.
  ctx.font = "bold 12px sans-serif";
  ctx.lineWidth = 3;
  ctx.strokeStyle = "#fff";
  ctx.strokeText(view.label, C, 125);
  ctx.fillText(view.label, C, 125);
}

function drawEyes(ctx: CanvasRenderingContext2D, view: View, t: number) {
  const wide = view.behavior === "drag" || view.behavior === "fall" || view.mood === "scream";
  const blink = view.behavior === "sleep" || (!wide && t % 4 < 0.15);
  const look = view.behavior === "confused" ? Math.sin(t * 3) * 5 : 0;
  ctx.fillStyle = LINE;
  for (const x of [-14 + look, 14 + look]) {
    ctx.beginPath();
    if (blink) {
      ctx.moveTo(x - 6, -7);
      ctx.lineTo(x + 6, -7);
      ctx.stroke();
    } else {
      ctx.arc(x, -8, wide ? 6 : 4, 0, Math.PI * 2);
      ctx.fill();
    }
  }
}

function drawMouth(ctx: CanvasRenderingContext2D, behavior: View["behavior"], curve: number, mood: View["mood"]) {
  ctx.beginPath();
  const open = behavior === "drag" || behavior === "fall" || (mood === "scream" && behavior !== "sleep");
  if (open) {
    ctx.ellipse(0, 18, 8, 11, 0, 0, Math.PI * 2);
    ctx.fill();
    return;
  }
  ctx.moveTo(-14, 14);
  ctx.quadraticCurveTo(0, 14 + curve * 18, 14, 14);
  ctx.stroke();
}

function drawBandage(ctx: CanvasRenderingContext2D) {
  ctx.save();
  ctx.translate(22, -28);
  ctx.rotate(0.6);
  ctx.fillStyle = "#fff";
  ctx.lineWidth = 1.5;
  for (const [w, h] of [[24, 8], [8, 24]]) {
    ctx.fillRect(-w / 2, -h / 2, w, h);
    ctx.strokeRect(-w / 2, -h / 2, w, h);
  }
  ctx.fillRect(-4, -4, 8, 8);
  ctx.restore();
}

function drawSweat(ctx: CanvasRenderingContext2D, t: number) {
  ctx.fillStyle = "#4fc3f7";
  ctx.beginPath();
  ctx.ellipse(-30, -16 + ((t * 10) % 16), 3, 5, 0, 0, Math.PI * 2);
  ctx.fill();
}

/** 꿈 풍선. 잠자기 그림이 없는 캐릭터 이미지 위에도 겹쳐 그린다. */
export function drawBalloon(ctx: CanvasRenderingContext2D, dream: View["dream"], t: number) {
  const happy = dream === "happy";
  const y = 22 + Math.sin(t * 2) * 2;
  ctx.fillStyle = happy ? "#fff" : "#6b7080";
  ctx.strokeStyle = LINE;
  ctx.lineWidth = 1.5;
  for (const [x, cy, r] of [[84, y + 24, 3], [92, y + 17, 5], [106, y, 18]]) {
    ctx.beginPath();
    ctx.arc(x, cy, r, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
  }
  ctx.textAlign = "center";
  ctx.font = "18px sans-serif";
  ctx.fillStyle = happy ? "#e91e63" : "#ffe082";
  ctx.fillText(happy ? (t % 4 < 2 ? "♥" : "★") : "⚡", 106, y + 6);
}
