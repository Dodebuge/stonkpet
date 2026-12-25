import { defineConfig } from "vite";

// Tauri는 고정 포트를 쓰고, Rust 오류가 터미널에 보이도록 화면을 지우지 않는다.
// 창마다 HTML이 하나씩 있다: 캐릭터, 말풍선, 설정.
export default defineConfig({
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/target/**", "**/src-tauri/**"] } },
  build: {
    target: "es2022",
    rollupOptions: { input: ["index.html", "bubble.html", "settings.html"] },
  },
});
