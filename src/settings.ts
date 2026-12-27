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
interface Pet {
  id: string;
  market: string;
  symbol: string;
  character: string;
  quoteProvider: string;
  basis: { mode: string; startPrice: string; currency: string; holdingsProvider: string | null };
  fixedPosition?: [number, number];
}
interface Settings {
  pets: Pet[];
  dream: { basis: string };
  characters: Record<string, Character>;
  ui: { colorScheme: string; hidePrices: boolean; openSessions: string; startAtLogin: boolean; placement: string };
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
/** 편집 중인 설정. 저장을 누르기 전까지는 앱에 적용되지 않는다. */
let settings: Settings;
/** 지금 폼에 보이는 캐릭터의 순서. */
let current = 0;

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

/** `prefix-1`부터 아직 쓰지 않은 이름을 고른다. */
function freeName(prefix: string, used: string[]) {
  let n = 1;
  while (used.includes(`${prefix}-${n}`)) n++;
  return `${prefix}-${n}`;
}

/** 국내 코드는 숫자로, 미국 코드는 영문만으로 되어 있다. 알 수 없으면 고른 값을 쓴다. */
function marketOf(symbol: string, chosen: string) {
  if (/^[A-Z][A-Z.-]*$/i.test(symbol)) return "us";
  return /^\d/.test(symbol) ? "kr" : chosen;
}

function syncMarket() {
  $("market").value = marketOf($("symbol").value.trim(), $("market").value);
}

function fillPet() {
  const pet = settings.pets[current];
  const names = settings.pets.map((p, i) => new Option(`${i + 1}. ${p.symbol}`, String(i), false, i === current));
  $<HTMLSelectElement>("pet").replaceChildren(...names);
  $<HTMLButtonElement>("removePet").disabled = settings.pets.length === 1;
  $("quoteProvider").value = pet.quoteProvider;
  $("market").value = pet.market;
  $("symbol").value = pet.symbol;
  syncMarket();
  $("basisMode").value = pet.basis.mode;
  $("holdingsProvider").value = pet.basis.holdingsProvider === pet.quoteProvider ? "" : (pet.basis.holdingsProvider ?? "");
  $("startPrice").value = pet.basis.startPrice;
  $("fixedX").value = pet.fixedPosition?.[0].toString() ?? "";
  $("fixedY").value = pet.fixedPosition?.[1].toString() ?? "";
  fillCharacter();
}

function fillCharacter() {
  const name = settings.pets[current].character;
  const character = settings.characters[name];
  const sets = Object.keys(settings.characters).map((n) => new Option(n, n, false, n === name));
  $<HTMLSelectElement>("character").replaceChildren(...sets);
  $("basePath").value = character.basePath;
  $("displaySize").value = String(character.displaySize);
  rows.length = 0;
  $<HTMLTableSectionElement>("clips").replaceChildren();
  for (const [group, title, names] of GROUPS) {
    for (const [name, label] of Object.entries(names)) {
      addRow(group, name, `${title}: ${label}`, character[group][name]);
    }
  }
}

function fill() {
  fillPet();
  $("dreamBasis").value = settings.dream.basis;
  $("openSessions").value = settings.ui.openSessions;
  $("colorScheme").value = settings.ui.colorScheme;
  $("placement").value = settings.ui.placement;
  $("hidePrices").checked = settings.ui.hidePrices;
  $("startAtLogin").checked = settings.ui.startAtLogin;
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

/** 폼의 값을 편집 중인 설정에 덮어쓴다. 화면에 없는 항목은 그대로 둔다. */
function readForm() {
  syncMarket();
  const next = settings;
  const pet = next.pets[current];
  pet.quoteProvider = $("quoteProvider").value;
  pet.market = $("market").value;
  pet.symbol = $("symbol").value.trim().toUpperCase();
  pet.basis.mode = $("basisMode").value;
  pet.basis.holdingsProvider = $("holdingsProvider").value || null;
  pet.basis.startPrice = $("startPrice").value.trim();
  pet.basis.currency = pet.market === "kr" ? "KRW" : "USD";
  const [x, y] = [$("fixedX").value, $("fixedY").value];
  // 한쪽만 적으면 가로는 가운데, 세로는 맨 아래로 본다.
  pet.fixedPosition = x || y ? [Number(x || 50), Number(y || 100)] : undefined;
  next.characters[pet.character] = readCharacter();
  next.dream.basis = $("dreamBasis").value;
  next.ui.openSessions = $("openSessions").value;
  next.ui.colorScheme = $("colorScheme").value;
  next.ui.placement = $("placement").value;
  next.ui.hidePrices = $("hidePrices").checked;
  next.ui.startAtLogin = $("startAtLogin").checked;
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
/** 앱이 새로 연결한 증권사로 옮긴 것을 편집 중인 설정에도 반영한다. 다른 칸은 그대로 둔다. */
function useBroker(name: string) {
  for (const pet of settings.pets) {
    if (pet.quoteProvider !== "mock") continue;
    pet.quoteProvider = name;
    pet.basis.holdingsProvider = null;
  }
  if ($("quoteProvider").value !== "mock") return;
  $("quoteProvider").value = name;
  $("holdingsProvider").value = "";
}

async function showToss() {
  const connected = await invoke<boolean>("toss_connected");
  $("tossStatus").textContent = connected ? "키 등록됨" : "연결 안 됨";
  $<HTMLButtonElement>("tossTest").disabled = !connected;
  $<HTMLButtonElement>("tossDisconnect").disabled = !connected;
  $<HTMLButtonElement>("tossAccounts").disabled = !connected;
  if (!connected) showAccounts([]);
}

async function showKb() {
  const connected = await invoke<boolean>("kb_connected");
  $("kbStatus").textContent = connected ? "키 등록됨" : "연결 안 됨";
  $<HTMLButtonElement>("kbTest").disabled = !connected;
  $<HTMLButtonElement>("kbDisconnect").disabled = !connected;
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
/** 앱에 적용된 기준 방식. 메뉴에서 바꾼 것을 알아내려고 기억한다. */
const appliedModes = new Map<string, string>();
function rememberModes(applied: Settings) {
  for (const pet of applied.pets) appliedModes.set(pet.id, pet.basis.mode);
}
// 메뉴에서 기준을 바꿨으면 열려 있던 설정 창에도 반영한다.
window.addEventListener("focus", () =>
  void run(async () => {
    if (!settings) return;
    const applied = await invoke<Settings>("get_settings");
    for (const { id, basis } of applied.pets) {
      const index = settings.pets.findIndex((p) => p.id === id);
      if (index < 0 || basis.mode === appliedModes.get(id)) continue;
      settings.pets[index].basis.mode = basis.mode;
      if (index === current) $("basisMode").value = basis.mode;
    }
    rememberModes(applied);
  }),
);

/** 폼을 간직하고 다른 캐릭터를 보여 준다. */
async function showPet(index: number) {
  current = index;
  fillPet();
  await inspect();
}
$("pet").addEventListener("change", () =>
  void run(async () => {
    const next = Number($("pet").value);
    readForm();
    await showPet(next);
  }),
);
for (const id of ["symbol", "market"]) $(id).addEventListener("change", syncMarket);
$("addPet").addEventListener("click", () =>
  void run(async () => {
    readForm();
    const pet = structuredClone(settings.pets[current]);
    pet.id = freeName("pet", settings.pets.map((p) => p.id));
    pet.fixedPosition = undefined; // 같은 자리에 겹치지 않게 한다
    settings.pets.push(pet);
    await showPet(settings.pets.length - 1);
    say("종목 코드와 시작가를 바꾸고 저장하세요");
  }),
);
$("removePet").addEventListener("click", () =>
  void run(async () => {
    settings.pets.splice(current, 1);
    await showPet(Math.min(current, settings.pets.length - 1));
    say("저장하면 화면에서 사라집니다");
  }),
);
$("character").addEventListener("change", () =>
  void run(async () => {
    const next = $("character").value;
    readForm();
    settings.pets[current].character = next;
    fillCharacter();
    await inspect();
  }),
);
$("addCharacter").addEventListener("click", () =>
  void run(async () => {
    readForm();
    const name = freeName("character", Object.keys(settings.characters));
    const { basePath, displaySize } = readCharacter();
    settings.characters[name] = { basePath, displaySize, idle: {}, walk: {}, sleep: {}, common: {} };
    settings.pets[current].character = name;
    fillCharacter();
    await inspect();
    say("이미지 경로를 지정하고 저장하세요. 비워 두면 내장 그림을 씁니다");
  }),
);

$("tossConnect").addEventListener("click", () =>
  void run(async () => {
    say("토스증권에 연결하는 중...");
    const keys = { clientId: $("tossId").value, clientSecret: $("tossSecret").value };
    const result = await invoke<string>("connect_toss", keys);
    $("tossId").value = $("tossSecret").value = "";
    await showToss();
    useBroker("toss");
    say(result);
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
$("kbConnect").addEventListener("click", () =>
  void run(async () => {
    say("KB증권에 연결하는 중...");
    const keys = { appKey: $("kbKey").value, appSecret: $("kbSecret").value };
    const result = await invoke<string>("connect_kb", keys);
    $("kbKey").value = $("kbSecret").value = "";
    await showKb();
    useBroker("kb");
    say(result);
  }),
);
$("kbTest").addEventListener("click", () =>
  void run(async () => {
    say("연결을 시험하는 중...");
    say(await invoke<string>("test_kb"));
  }),
);
$("kbDisconnect").addEventListener("click", () =>
  void run(async () => {
    try {
      await invoke("disconnect_kb");
    } finally {
      await showKb();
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
    readForm();
    fillPet();
    await inspect();
    await invoke("save_settings", { settings });
    rememberModes(settings);
    say("저장하고 적용했습니다");
  });
});

await run(async () => {
  settings = await invoke<Settings>("get_settings");
  rememberModes(settings);
  fill();
  await showToss();
  await showKb();
  await inspect();
});
