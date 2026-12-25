/**
 * 설정 창. Rust에서 받은 설정을 폼에 채우고, 저장할 때 바뀐 값만 덮어써서 돌려준다.
 * 가격은 문자열 그대로 다루고 계산하지 않는다. 검증은 Rust가 한다.
 */
import { convertFileSrc, invoke } from "@tauri-apps/api/core";

interface Clip {
  path: string;
  fps?: number;
}
type Group = "idle" | "walk" | "sleep" | "common";
interface Character extends Record<Group, Record<string, Clip>> {
  basePath: string;
  displaySize: number;
}
interface Settings {
  pets: {
    market: string;
    symbol: string;
    character: string;
    quoteProvider: string;
    basis: { mode: string; startPrice: string; currency: string; holdingsProvider: string | null };
  }[];
  dream: { basis: string };
  characters: Record<string, Character>;
  ui: { colorScheme: string; hidePrices: boolean; openSessions: string; placement: string };
}
interface Report {
  key: string;
  count: number;
  first: string | null;
  error: string | null;
}

const MOODS = { frenzy: "광기", joy: "즐거움", healthy: "건강", calm: "평온", gloomy: "우울", scream: "절규" };
const GROUPS: [Group, string, Record<string, string>][] = [
  ["idle", "대기", { ...MOODS, patient: "환자" }],
  ["walk", "걷기", MOODS], // 환자는 걷지 않는다
  ["sleep", "잠", { happy: "행복한 꿈", plain: "꿈 없는 잠", nightmare: "악몽" }],
  ["common", "공통", { drag: "집힘", fall: "낙하", land: "착지", confused: "연결 이상" }],
];

const $ = <T extends HTMLElement = HTMLInputElement>(id: string) => document.getElementById(id) as T;
const message = $<HTMLOutputElement>("message");

interface Row {
  group: Group;
  name: string;
  path: HTMLInputElement;
  fps: HTMLInputElement;
  image: HTMLImageElement;
  status: HTMLElement;
}
const rows: Row[] = [];
let settings: Settings;

function say(text: string, isError = false) {
  message.textContent = text;
  message.className = isError ? "error" : "";
}

/** 명령을 실행하고 오류를 화면 아래에 표시한다. */
async function run(action: () => Promise<void>) {
  try {
    await action();
  } catch (e) {
    say(String(e), true);
  }
}

async function pick(target: HTMLInputElement, folder: boolean) {
  const path = await invoke<string | null>("pick_path", { folder });
  if (path !== null) target.value = path;
}

function button(text: string, label: string, onClick: () => Promise<void>) {
  const el = document.createElement("button");
  el.type = "button";
  el.textContent = text;
  el.setAttribute("aria-label", label);
  el.addEventListener("click", () => void run(onClick));
  return el;
}

function addRow(group: Group, name: string, label: string, clip?: Clip) {
  const path = document.createElement("input");
  path.type = "text";
  path.value = clip?.path ?? "";
  path.setAttribute("aria-label", `${label} 경로`);
  const fps = document.createElement("input");
  fps.type = "number";
  fps.min = "1";
  fps.max = "60";
  fps.value = clip?.fps?.toString() ?? "";
  fps.setAttribute("aria-label", `${label} fps`);
  const image = document.createElement("img");
  image.alt = "";
  image.hidden = true;
  const status = document.createElement("span");
  const cells: (string | Node)[][] = [
    [label],
    [path],
    [
      button("폴더", `${label} 폴더 선택`, () => pick(path, true)),
      button("GIF", `${label} GIF 선택`, () => pick(path, false)),
    ],
    [fps],
    [image],
    [status],
  ];
  const tr = $<HTMLTableSectionElement>("clips").insertRow();
  for (const cell of cells) tr.insertCell().append(...cell);
  rows.push({ group, name, path, fps, image, status });
}

function fill() {
  const pet = settings.pets[0];
  const character = settings.characters[pet.character];
  $("quoteProvider").value = pet.quoteProvider;
  $("market").value = pet.market;
  $("symbol").value = pet.symbol;
  $("basisMode").value = pet.basis.mode;
  $("startPrice").value = pet.basis.startPrice;
  $("basePath").value = character.basePath;
  $("displaySize").value = String(character.displaySize);
  $("dreamBasis").value = settings.dream.basis;
  $("openSessions").value = settings.ui.openSessions;
  $("colorScheme").value = settings.ui.colorScheme;
  $("placement").value = settings.ui.placement;
  $("hidePrices").checked = settings.ui.hidePrices;
  for (const [group, title, names] of GROUPS) {
    for (const [name, label] of Object.entries(names)) {
      addRow(group, name, `${title}: ${label}`, character[group][name]);
    }
  }
}

/** 폼의 이미지 설정. */
function readCharacter(): Character {
  const out: Character = {
    basePath: $("basePath").value.trim(),
    displaySize: Number($("displaySize").value),
    idle: {},
    walk: {},
    sleep: {},
    common: {},
  };
  for (const row of rows) {
    const path = row.path.value.trim();
    if (!path) continue;
    out[row.group][row.name] = row.fps.value ? { path, fps: Number(row.fps.value) } : { path };
  }
  return out;
}

/** 폼의 값을 원래 설정에 덮어쓴다. 화면에 없는 항목은 그대로 둔다. */
function readForm(): Settings {
  const next = structuredClone(settings);
  const pet = next.pets[0];
  pet.quoteProvider = $("quoteProvider").value;
  pet.market = $("market").value;
  pet.symbol = $("symbol").value.trim().toUpperCase();
  pet.basis.mode = $("basisMode").value;
  pet.basis.holdingsProvider = pet.basis.mode === "average" ? pet.quoteProvider : null;
  pet.basis.startPrice = $("startPrice").value.trim();
  pet.basis.currency = pet.market === "kr" ? "KRW" : "USD";
  next.characters[pet.character] = readCharacter();
  next.dream.basis = $("dreamBasis").value;
  next.ui.openSessions = $("openSessions").value;
  next.ui.colorScheme = $("colorScheme").value;
  next.ui.placement = $("placement").value;
  next.ui.hidePrices = $("hidePrices").checked;
  return next;
}

async function inspect() {
  const reports = await invoke<Report[]>("inspect_images", { character: readCharacter() });
  const byKey = new Map(reports.map((r) => [r.key, r]));
  for (const row of rows) {
    const report = byKey.get(`${row.group}.${row.name}`);
    row.status.textContent = report ? (report.error ?? `${report.count}장`) : "";
    row.status.className = report?.error ? "error" : "";
    row.image.hidden = !report?.first;
    if (report?.first) row.image.src = convertFileSrc(report.first, "petimg");
  }
}

/** 키가 등록돼 있는지만 표시한다. 저장된 키는 받아 올 수 없다. */
async function showToss() {
  const connected = await invoke<boolean>("toss_connected");
  $("tossStatus").textContent = connected ? "키 등록됨" : "연결 안 됨";
  $<HTMLButtonElement>("tossTest").disabled = !connected;
  $<HTMLButtonElement>("tossDisconnect").disabled = !connected;
  $<HTMLButtonElement>("tossAccounts").disabled = !connected;
  if (!connected) showAccounts([]);
}

interface Account {
  seq: number;
  label: string;
  selected: boolean;
}

function showAccounts(accounts: Account[]) {
  const select = $<HTMLSelectElement>("tossAccount");
  select.replaceChildren(...accounts.map((a) => new Option(a.label, String(a.seq), false, a.selected)));
  if (!accounts.some((a) => a.selected)) select.selectedIndex = -1;
  select.disabled = accounts.length === 0;
}

$("tossAccounts").addEventListener("click", () =>
  void run(async () => {
    say("계좌를 불러오는 중...");
    const accounts = await invoke<Account[]>("toss_accounts");
    showAccounts(accounts);
    say(accounts.length ? "평단가를 조회할 계좌를 고르세요" : "조회할 수 있는 계좌가 없습니다");
  }),
);
$("tossAccount").addEventListener("change", () =>
  void run(async () => {
    await invoke("select_toss_account", { seq: Number($("tossAccount").value) });
    say("계좌를 저장했습니다");
  }),
);
// 메뉴에서 기준을 바꿨으면 열려 있던 설정 창에도 반영한다.
window.addEventListener("focus", () =>
  void run(async () => {
    if (!settings) return;
    const { mode, holdingsProvider } = (await invoke<Settings>("get_settings")).pets[0].basis;
    const basis = settings.pets[0].basis;
    if (mode !== basis.mode) $("basisMode").value = mode;
    Object.assign(basis, { mode, holdingsProvider });
  }),
);

$("tossConnect").addEventListener("click", () =>
  void run(async () => {
    say("토스증권에 연결하는 중...");
    const keys = { clientId: $("tossId").value, clientSecret: $("tossSecret").value };
    const result = await invoke<string>("connect_toss", keys);
    $("tossId").value = $("tossSecret").value = "";
    await showToss();
    const hint = $("quoteProvider").value === "toss" ? "" : ". 시세 제공자를 토스증권으로 바꾸고 저장하세요";
    say(result + hint);
  }),
);
$("tossTest").addEventListener("click", () =>
  void run(async () => {
    say("연결을 시험하는 중...");
    say(await invoke<string>("test_toss"));
  }),
);
$("tossDisconnect").addEventListener("click", () =>
  void run(async () => {
    try {
      await invoke("disconnect_toss");
    } finally {
      await showToss();
    }
    say("저장된 키를 지웠습니다");
  }),
);
$("pickBase").addEventListener("click", () => void run(() => pick($("basePath"), true)));
$("inspect").addEventListener("click", () => void run(inspect));
$("fillPrice").addEventListener("click", () =>
  void run(async () => {
    const query = {
      provider: $("quoteProvider").value,
      market: $("market").value,
      symbol: $("symbol").value.trim().toUpperCase(),
    };
    $("startPrice").value = await invoke<string>("current_price", query);
  }),
);
$<HTMLFormElement>("form").addEventListener("submit", (e) => {
  e.preventDefault();
  void run(async () => {
    say("저장하는 중...");
    const next = readForm();
    await inspect();
    await invoke("save_settings", { settings: next });
    settings = next;
    say("저장하고 적용했습니다");
  });
});

await run(async () => {
  settings = await invoke<Settings>("get_settings");
  fill();
  await showToss();
  await inspect();
});
