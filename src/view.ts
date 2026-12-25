/** Rust의 `state::View`와 같은 모양. 캐릭터 창이 무엇을 그릴지 정한다. */
export interface View {
  behavior: "idle" | "walk" | "sleep" | "confused" | "drag" | "fall" | "land";
  mood: "patient" | "scream" | "gloomy" | "calm" | "healthy" | "joy" | "frenzy";
  dream: "nightmare" | "plain" | "happy";
  label: string;
  flip: boolean;
  /** 비어 있으면 내장 임시 그림을 쓴다. */
  frames: string[];
  delays: number[];
  once: boolean;
  bob: boolean;
  balloon: boolean;
}
