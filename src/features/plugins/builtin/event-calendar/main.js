/*
 * 事件日历 —— CC GUI Tier-1 插件（单文件 ESM：无 import、无 JSX、无构建）。
 * 随 CC GUI 桌面端内置：同目录 index.ts 直接引入本文件、manifest.json 与 styles.css（唯一一份），
 * 经正常 PluginContext 管线加载；仅本地桌面主界面激活，Web 远程不登记也不运行（activate 另有守卫）。
 *
 * 入口：侧栏「事件日历」→ 中央页签；状态栏常驻最近事件倒计时与到期提醒。
 * 数据：只经 ctx.storage（宿主按插件 id 隔离的 KV）。
 *   - "calendar"：{ schema, events[], tombstones{}, acks{}, shown{} }；事件时间以 UTC ISO 绝对时间保存。
 *   - "draft"：仅在宿主更新/重载插件前保存未提交的表单，重新激活后恢复并删除。
 * 提醒：只在 CC GUI 运行、插件处于启用状态时于应用内显示（状态栏 + 页签横幅）；不发系统通知。
 * 写入：共享 KV 是权威状态。所有写入（保存、删除、确认、提醒首次领取）在同一把排他锁内
 *   「重读 → 合并 → 修改 → 写入」；锁用 Web Locks（同源上下文共享），没有时退回模块内队列。
 *   桌面端单实例且只有主窗口激活插件，这把锁主要保证重载交替时的旧/新实例不互相覆盖。
 *   写入成功后经 BroadcastChannel 发不含日程内容的变更信号，其余同源实例重读；另有周期与前台重读兜底。
 * 调度、订阅与监听全部挂在 activate 作用域，返回的清理函数统一释放。
 */

const STORAGE_KEY = "calendar";
const DRAFT_KEY = "draft";
const SCHEMA_VERSION = 1;

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** 提醒时间已过但事件结束后 12 小时内（含应用关闭期间错过的）仍补显示一次，等待确认。 */
const MISSED_GRACE_MS = 12 * HOUR;
/** 删除标记保留期：多窗口合并时用于识别已删除事件。 */
const TOMBSTONE_RETENTION_MS = 90 * DAY;
/** 定时器最长间隔：系统休眠、改时钟后最多 30 秒内按真实时钟重算。 */
const MAX_TICK_MS = 30 * SECOND;
const MIN_TICK_MS = 50;
/** 周期性重读存储，合并同一存储上其它实例（如重载交替时的旧实例）写入的变更。 */
const SYNC_INTERVAL_MS = 60 * SECOND;
const PULSE_MS = 4 * SECOND;
/** 等待其它实例释放存储锁的上限：超时则本次写入失败并提示，绝不在无锁状态下写入。 */
const LOCK_WAIT_MS = 15 * SECOND;
/** 提醒领取（持久化 shown）失败后的重试间隔；期间提醒照常显示，只是不闪烁/播报。 */
const CLAIM_RETRY_MS = 30 * SECOND;
const COPY_FEEDBACK_MS = 1500;
const MAX_REMIND_MINUTES = 7 * 24 * 60;
const YEAR_MIN = 1970;
const YEAR_MAX = 2100;
const LIMITS = { title: 120, note: 2000, link: 2048 };
const DEFAULT_REMIND = 15;

const REMIND_CHOICES = [
  { value: "none", label: "不提醒", minutes: null },
  { value: "0", label: "开始时", minutes: 0 },
  { value: "5", label: "提前 5 分钟", minutes: 5 },
  { value: "10", label: "提前 10 分钟", minutes: 10 },
  { value: "15", label: "提前 15 分钟", minutes: 15 },
  { value: "30", label: "提前 30 分钟", minutes: 30 },
  { value: "60", label: "提前 1 小时", minutes: 60 },
  { value: "120", label: "提前 2 小时", minutes: 120 },
  { value: "1440", label: "提前 1 天", minutes: 1440 },
];
const WEEKDAYS = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
const GRID_WEEKDAYS = ["一", "二", "三", "四", "五", "六", "日"];
const FIELD_NAMES = ["title", "date", "startTime", "endDate", "endTime", "timeZone", "remind", "note", "link"];
const FALLBACK_ZONES = [
  "UTC", "Asia/Singapore", "Asia/Shanghai", "Asia/Hong_Kong", "Asia/Taipei", "Asia/Tokyo", "Asia/Seoul",
  "Asia/Kolkata", "Asia/Dubai", "Europe/London", "Europe/Paris", "Europe/Berlin", "America/New_York",
  "America/Chicago", "America/Denver", "America/Los_Angeles", "America/Sao_Paulo", "Australia/Sydney",
];

// ---------------------------------------------------------------------------
// 通用工具
// ---------------------------------------------------------------------------

const pad2 = (n) => String(n).padStart(2, "0");
const cx = (...parts) => parts.filter(Boolean).join(" ");
const isPlainObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const errorText = (error) => {
  const text = error instanceof Error ? error.message : String(error ?? "");
  return text || "未知错误";
};
/** 无原型的映射：键来自存储数据，避免 "__proto__" 之类的键改写原型。 */
const stampMap = (source) => {
  const out = Object.create(null);
  if (source) for (const [k, v] of Object.entries(source)) out[k] = v;
  return out;
};

function newId() {
  try {
    if (globalThis.crypto && typeof globalThis.crypto.randomUUID === "function") return globalThis.crypto.randomUUID();
  } catch {
    // 回落到时间 + 随机串。
  }
  return `ev-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

// ---------------------------------------------------------------------------
// 时间与时区
// ---------------------------------------------------------------------------

function localTimeZone() {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

const zoneFormatters = new Map();
function zoneFormatter(zone) {
  let formatter = zoneFormatters.get(zone);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat("en-US", {
      timeZone: zone, hourCycle: "h23", weekday: "short",
      year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", second: "numeric",
    });
    zoneFormatters.set(zone, formatter);
  }
  return formatter;
}

function isValidTimeZone(zone) {
  if (typeof zone !== "string" || !zone || zone.length > 64) return false;
  try {
    zoneFormatter(zone);
    return true;
  } catch {
    return false;
  }
}

const WEEKDAY_INDEX = { Sun: 0, Mon: 1, Tue: 2, Wed: 3, Thu: 4, Fri: 5, Sat: 6 };

/** 某绝对时刻在指定 IANA 时区的墙上时间。 */
function wallParts(ms, zone) {
  const parts = {};
  for (const part of zoneFormatter(zone).formatToParts(new Date(ms))) parts[part.type] = part.value;
  return {
    y: Number(parts.year), mo: Number(parts.month), d: Number(parts.day),
    h: Number(parts.hour) % 24, mi: Number(parts.minute), s: Number(parts.second),
    wd: WEEKDAY_INDEX[parts.weekday] ?? 0,
  };
}

function zoneOffsetMs(ms, zone) {
  const p = wallParts(ms, zone);
  return Date.UTC(p.y, p.mo - 1, p.d, p.h, p.mi, p.s) - Math.floor(ms / SECOND) * SECOND;
}

/**
 * 指定时区的墙上时间 → UTC 毫秒。夏令时跳过的时间（不存在）返回 NaN；
 * 回拨造成的重复时间取较早的一次。
 */
function zonedWallToUtc(wall, zone) {
  const wallAsUtc = Date.UTC(wall.y, wall.mo - 1, wall.d, wall.h, wall.mi);
  let guess = wallAsUtc - zoneOffsetMs(wallAsUtc, zone);
  for (let i = 0; i < 3; i += 1) {
    const next = wallAsUtc - zoneOffsetMs(guess, zone);
    if (next === guess) break;
    guess = next;
  }
  const back = wallParts(guess, zone);
  if (back.y !== wall.y || back.mo !== wall.mo || back.d !== wall.d || back.h !== wall.h || back.mi !== wall.mi) return NaN;
  return guess;
}

function localParts(ms) {
  const d = new Date(ms);
  return { y: d.getFullYear(), mo: d.getMonth() + 1, d: d.getDate(), h: d.getHours(), mi: d.getMinutes(), wd: d.getDay() };
}

const sameDay = (a, b) => a.y === b.y && a.mo === b.mo && a.d === b.d;
const dateKey = (p) => `${p.y}-${pad2(p.mo)}-${pad2(p.d)}`;
const fmtHm = (p) => `${pad2(p.h)}:${pad2(p.mi)}`;
const fmtMonthDay = (p, withYear) => `${withYear ? `${p.y}年` : ""}${p.mo}月${p.d}日`;
const fmtDay = (p, withYear) => `${fmtMonthDay(p, withYear)} ${WEEKDAYS[p.wd]}`;

function formatOffset(offsetMs) {
  const sign = offsetMs < 0 ? "-" : "+";
  const total = Math.round(Math.abs(offsetMs) / MINUTE);
  return `UTC${sign}${pad2(Math.floor(total / 60))}:${pad2(total % 60)}`;
}
const localOffsetLabel = (ms) => formatOffset(-new Date(ms).getTimezoneOffset() * MINUTE);
const zoneOffsetLabel = (ms, zone) => formatOffset(zoneOffsetMs(ms, zone));

function fmtUtc(ms) {
  const iso = new Date(ms).toISOString();
  return `${iso.slice(0, 10)} ${iso.slice(11, 16)}`;
}

function fmtUtcRange(startMs, endMs) {
  const start = fmtUtc(startMs);
  if (endMs == null) return `UTC ${start}`;
  const end = fmtUtc(endMs);
  return `UTC ${start} – ${end.slice(0, 10) === start.slice(0, 10) ? end.slice(11) : end}`;
}

function fmtLocalRange(startMs, endMs, nowMs) {
  const s = localParts(startMs);
  let text = `${fmtDay(s, s.y !== localParts(nowMs).y)} ${fmtHm(s)}`;
  if (endMs != null) {
    const e = localParts(endMs);
    text += sameDay(s, e) ? ` – ${fmtHm(e)}` : ` – ${fmtDay(e, e.y !== s.y)} ${fmtHm(e)}`;
  }
  return text;
}

function fmtZoneRange(startMs, endMs, zone) {
  const s = wallParts(startMs, zone);
  let text = `${fmtMonthDay(s, false)} ${fmtHm(s)}`;
  if (endMs != null) {
    const e = wallParts(endMs, zone);
    text += sameDay(s, e) ? ` – ${fmtHm(e)}` : ` – ${fmtMonthDay(e, false)} ${fmtHm(e)}`;
  }
  return text;
}

/** precision="second" 时一小时内精确到秒（状态栏倒计时），否则精确到分钟。 */
function formatDuration(ms, precision = "minute") {
  const abs = Math.max(0, ms);
  if (abs >= DAY) {
    const d = Math.floor(abs / DAY);
    const h = Math.floor((abs % DAY) / HOUR);
    return h ? `${d} 天 ${h} 小时` : `${d} 天`;
  }
  if (abs >= HOUR) {
    const h = Math.floor(abs / HOUR);
    const m = Math.floor((abs % HOUR) / MINUTE);
    return m ? `${h} 小时 ${m} 分` : `${h} 小时`;
  }
  if (precision === "second") {
    if (abs >= MINUTE) return `${Math.floor(abs / MINUTE)} 分 ${pad2(Math.floor((abs % MINUTE) / SECOND))} 秒`;
    return `${Math.floor(abs / SECOND)} 秒`;
  }
  if (abs >= MINUTE) return `${Math.floor(abs / MINUTE)} 分钟`;
  return "不到 1 分钟";
}

function displayUnit(diff, precision) {
  if (diff >= DAY) return HOUR;
  if (diff >= HOUR) return MINUTE;
  return precision === "second" ? SECOND : MINUTE;
}

/** 距离倒计时文案下一次变化的毫秒数（用于对齐定时器，避免逐帧轮询）。 */
function msUntilLabelChange(target, now, precision) {
  const diff = target - now;
  if (diff > 0) {
    // 剩余时间按整单位向下取整：diff 跌破当前整单位（diff % unit + 1 毫秒后）文案即变化；
    // 跨过天/小时/分钟阈值时显示单位本身也会变化。
    let wait = (diff % displayUnit(diff, precision)) + 1;
    for (const threshold of [DAY, HOUR, MINUTE]) {
      if (diff >= threshold) wait = Math.min(wait, diff - threshold + 1);
    }
    return wait;
  }
  const elapsed = -diff;
  const unit = displayUnit(elapsed, precision);
  return unit - (elapsed % unit);
}

function parseDateInput(value) {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(String(value ?? "").trim());
  if (!m) return null;
  const y = Number(m[1]);
  const mo = Number(m[2]);
  const d = Number(m[3]);
  if (mo < 1 || mo > 12 || d < 1) return null;
  if (d > new Date(Date.UTC(y, mo, 0)).getUTCDate()) return null;
  return { y, mo, d };
}

function parseTimeInput(value) {
  const m = /^(\d{1,2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?$/.exec(String(value ?? "").trim());
  if (!m) return null;
  const h = Number(m[1]);
  const mi = Number(m[2]);
  if (h > 23 || mi > 59 || (m[3] !== undefined && Number(m[3]) > 59)) return null;
  return { h, mi };
}

function supportedZones() {
  try {
    const list = typeof Intl.supportedValuesOf === "function" ? Intl.supportedValuesOf("timeZone") : null;
    if (Array.isArray(list) && list.length > 0) return list;
  } catch {
    // 旧引擎：使用常用时区表。
  }
  return FALLBACK_ZONES;
}

function remindLabel(minutes) {
  const choice = REMIND_CHOICES.find((c) => c.minutes === minutes);
  if (choice) return choice.label;
  return `提前 ${formatDuration(minutes * MINUTE)}`;
}

// ---------------------------------------------------------------------------
// 数据模型：校验、合并、提醒计算
// ---------------------------------------------------------------------------

function emptyState() {
  return { events: [], tombstones: stampMap(), acks: stampMap(), shown: stampMap(), foreign: [] };
}

function sanitizeEvent(raw) {
  if (!isPlainObject(raw)) return null;
  const id = typeof raw.id === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(raw.id) ? raw.id : null;
  const title = typeof raw.title === "string" ? raw.title.trim() : "";
  const startMs = typeof raw.start === "string" ? Date.parse(raw.start) : NaN;
  const endMs = raw.end == null ? null : typeof raw.end === "string" ? Date.parse(raw.end) : NaN;
  if (!id || !title || title.length > LIMITS.title || !Number.isFinite(startMs)) return null;
  if (endMs !== null && !(Number.isFinite(endMs) && endMs > startMs)) return null;
  let remindMinutes = null;
  if (raw.remindMinutes != null) {
    if (!Number.isInteger(raw.remindMinutes) || raw.remindMinutes < 0 || raw.remindMinutes > MAX_REMIND_MINUTES) return null;
    remindMinutes = raw.remindMinutes;
  }
  const note = typeof raw.note === "string" ? raw.note : "";
  const link = typeof raw.link === "string" ? raw.link : "";
  if (note.length > LIMITS.note || link.length > LIMITS.link) return null;
  return {
    id, title, startMs, endMs, remindMinutes, note, link,
    timeZone: typeof raw.timeZone === "string" && raw.timeZone && raw.timeZone.length <= 64 ? raw.timeZone : "UTC",
    createdAt: Number.isFinite(raw.createdAt) ? raw.createdAt : 0,
    updatedAt: Number.isFinite(raw.updatedAt) ? raw.updatedAt : 0,
  };
}

function serializeEvent(ev) {
  return {
    id: ev.id,
    title: ev.title,
    start: new Date(ev.startMs).toISOString(),
    end: ev.endMs == null ? null : new Date(ev.endMs).toISOString(),
    timeZone: ev.timeZone,
    remindMinutes: ev.remindMinutes,
    note: ev.note,
    link: ev.link,
    createdAt: ev.createdAt,
    updatedAt: ev.updatedAt,
  };
}

function sanitizeStamps(raw) {
  const out = stampMap();
  if (!isPlainObject(raw)) return out;
  for (const [key, value] of Object.entries(raw)) {
    if (key.length <= 200 && Number.isFinite(value)) out[key] = value;
  }
  return out;
}

const UNREADABLE = "无法识别插件存储中的日历数据，已暂停写入以免覆盖原数据。";
const NEWER_SCHEMA = "日历数据由更新版本的事件日历写入，请升级插件后再编辑。";

/** 读取存储原值。无法识别的事件原样保留在 foreign 中，写回时不丢弃。 */
function sanitizeState(raw) {
  const state = emptyState();
  if (raw == null) return { state, readOnly: null };
  if (!isPlainObject(raw)) return { state, readOnly: UNREADABLE };
  const readOnly = Number.isFinite(raw.schema) && raw.schema > SCHEMA_VERSION ? NEWER_SCHEMA : null;
  const byId = new Map();
  for (const item of Array.isArray(raw.events) ? raw.events : []) {
    const ev = sanitizeEvent(item);
    if (!ev) {
      state.foreign.push(item);
      continue;
    }
    const prev = byId.get(ev.id);
    if (!prev || ev.updatedAt > prev.updatedAt) byId.set(ev.id, ev);
  }
  state.events = [...byId.values()];
  state.tombstones = sanitizeStamps(raw.tombstones);
  state.acks = sanitizeStamps(raw.acks);
  state.shown = sanitizeStamps(raw.shown);
  return { state, readOnly };
}

function serializeState(state) {
  return {
    schema: SCHEMA_VERSION,
    events: [...state.events.map(serializeEvent), ...state.foreign],
    tombstones: Object.fromEntries(Object.entries(state.tombstones)),
    acks: Object.fromEntries(Object.entries(state.acks)),
    shown: Object.fromEntries(Object.entries(state.shown)),
  };
}

const stateFingerprint = (state) => JSON.stringify(serializeState(state));

function compareEvents(a, b) {
  return a.startMs - b.startMs || (a.endMs ?? a.startMs) - (b.endMs ?? b.startMs) ||
    a.title.localeCompare(b.title) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}

function reminderKey(ev) {
  return ev.remindMinutes == null ? null : `${ev.id}@${ev.startMs}@${ev.remindMinutes}`;
}
const fireAt = (ev) => ev.startMs - ev.remindMinutes * MINUTE;
const eventEnd = (ev) => ev.endMs ?? ev.startMs;

function mergeStamps(a, b) {
  const out = stampMap(a);
  for (const [key, value] of Object.entries(b)) if (!(out[key] >= value)) out[key] = value;
  return out;
}

/** 排序并清理：删除标记超期即删，提醒确认/首次提示只保留仍有效的提醒键。 */
function normalizeState(state, now) {
  const live = new Set();
  for (const ev of state.events) {
    const key = reminderKey(ev);
    if (key) live.add(key);
  }
  const keep = (map, predicate) => {
    const out = stampMap();
    for (const [key, value] of Object.entries(map)) if (predicate(key, value)) out[key] = value;
    return out;
  };
  return {
    events: [...state.events].sort(compareEvents),
    tombstones: keep(state.tombstones, (_id, at) => now - at <= TOMBSTONE_RETENTION_MS),
    acks: keep(state.acks, (key) => live.has(key)),
    shown: keep(state.shown, (key) => live.has(key)),
    foreign: state.foreign,
  };
}

/**
 * 合并本地与存储中的两份状态：事件按 updatedAt 后写者胜（同值本地胜），删除标记不早于
 * 事件更新时间即视为已删除；提醒确认与首次提示取并集。用于多窗口并存或重载交错时不丢数据。
 */
function mergeStates(local, remote, now) {
  const tombstones = mergeStamps(remote.tombstones, local.tombstones);
  const byId = new Map();
  for (const ev of remote.events) byId.set(ev.id, ev);
  for (const ev of local.events) {
    const prev = byId.get(ev.id);
    if (!prev || ev.updatedAt >= prev.updatedAt) byId.set(ev.id, ev);
  }
  const events = [];
  for (const ev of byId.values()) {
    const deletedAt = tombstones[ev.id];
    if (deletedAt !== undefined && deletedAt >= ev.updatedAt) continue;
    events.push(ev);
  }
  const foreign = [];
  const seen = new Set();
  for (const item of [...remote.foreign, ...local.foreign]) {
    const sig = JSON.stringify(item);
    if (seen.has(sig)) continue;
    seen.add(sig);
    foreign.push(item);
  }
  return normalizeState({
    events,
    tombstones,
    acks: mergeStamps(remote.acks, local.acks),
    shown: mergeStamps(remote.shown, local.shown),
    foreign,
  }, now);
}

function reminderPhase(ev, now) {
  if (now < ev.startMs) return "before";
  if (ev.endMs != null) return now < ev.endMs ? "ongoing" : "ended";
  return "started";
}

/** 按真实时钟计算：到期未确认的提醒、进行中与下一个事件，以及下一次需要重算的时刻。 */
function computeAgenda(state, now) {
  const due = [];
  let ongoing = null;
  let next = null;
  let wakeAt = Infinity;
  for (const ev of state.events) {
    if (ev.remindMinutes != null) {
      const key = reminderKey(ev);
      if (!state.acks[key]) {
        const at = fireAt(ev);
        const expiresAt = eventEnd(ev) + MISSED_GRACE_MS;
        if (at > now) wakeAt = Math.min(wakeAt, at);
        else if (now < expiresAt) {
          due.push({ key, event: ev, at, phase: reminderPhase(ev, now) });
          wakeAt = Math.min(wakeAt, expiresAt);
        }
      }
    }
    if (ev.startMs > now) {
      if (!next || ev.startMs < next.startMs) next = ev;
      wakeAt = Math.min(wakeAt, ev.startMs);
    } else if (ev.endMs != null && now < ev.endMs) {
      if (!ongoing || ev.endMs < ongoing.endMs) ongoing = ev;
      wakeAt = Math.min(wakeAt, ev.endMs);
    }
  }
  due.sort((a, b) => a.event.startMs - b.event.startMs || a.at - b.at);
  return { due, ongoing, next, wakeAt };
}

function reminderText(reminder, now, precision) {
  const ev = reminder.event;
  switch (reminderPhase(ev, now)) {
    case "before":
      return `${formatDuration(ev.startMs - now, precision)}后开始`;
    case "ongoing":
      return `进行中 · 剩余 ${formatDuration(ev.endMs - now, precision)}`;
    case "started":
      return `已于 ${fmtHm(localParts(ev.startMs))} 开始`;
    default:
      return "已结束 · 错过提醒";
  }
}

function eventTiming(ev, now) {
  if (now < ev.startMs) return { kind: "upcoming", text: `${formatDuration(ev.startMs - now)}后开始` };
  if (ev.endMs != null && now < ev.endMs) return { kind: "ongoing", text: `进行中 · 剩余 ${formatDuration(ev.endMs - now)}` };
  return { kind: "past", text: ev.endMs == null ? "已开始" : "已结束" };
}

function reminderSummary(ev, state, now) {
  if (ev.remindMinutes == null) return "不提醒";
  const at = fireAt(ev);
  const atParts = localParts(at);
  const when = sameDay(atParts, localParts(ev.startMs)) ? fmtHm(atParts) : `${fmtMonthDay(atParts, false)} ${fmtHm(atParts)}`;
  let stateText;
  if (state.acks[reminderKey(ev)]) stateText = "已确认";
  else if (at > now) stateText = "待提醒";
  else if (now < eventEnd(ev) + MISSED_GRACE_MS) stateText = "待确认";
  else stateText = "已过期";
  return `${remindLabel(ev.remindMinutes)}（${when}）· ${stateText}`;
}

function eventsBetween(events, start, end) {
  return events.filter((ev) => (ev.endMs == null ? ev.startMs >= start && ev.startMs < end : ev.startMs < end && ev.endMs > start));
}

function buildMonthCells(year, month) {
  const first = new Date(year, month - 1, 1);
  const offset = (first.getDay() + 6) % 7; // 周一为一周第一天
  const cells = [];
  for (let i = 0; i < 42; i += 1) {
    const day = new Date(year, month - 1, 1 - offset + i);
    const p = { y: day.getFullYear(), mo: day.getMonth() + 1, d: day.getDate(), wd: day.getDay() };
    cells.push({
      ...p,
      start: new Date(p.y, p.mo - 1, p.d).getTime(),
      end: new Date(p.y, p.mo - 1, p.d + 1).getTime(),
      inMonth: p.mo === month,
    });
  }
  return cells;
}

// ---------------------------------------------------------------------------
// 表单校验（纯函数）
// ---------------------------------------------------------------------------

function validateForm(fields, now) {
  const errors = {};
  const title = String(fields.title ?? "").trim();
  if (!title) errors.title = "请填写标题";
  else if (title.length > LIMITS.title) errors.title = `标题最多 ${LIMITS.title} 个字符`;

  const zone = String(fields.timeZone ?? "");
  const zoneOk = isValidTimeZone(zone);
  if (!zoneOk) errors.timeZone = "请选择有效的时区";

  const date = parseDateInput(fields.date);
  if (!date) errors.date = "请选择有效的日期";
  else if (date.y < YEAR_MIN || date.y > YEAR_MAX) errors.date = `日期需在 ${YEAR_MIN}–${YEAR_MAX} 年之间`;
  const startTime = parseTimeInput(fields.startTime);
  if (!startTime) errors.startTime = "请填写有效的开始时间";

  let startMs = NaN;
  if (date && !errors.date && startTime && zoneOk) {
    startMs = zonedWallToUtc({ ...date, ...startTime }, zone);
    if (!Number.isFinite(startMs)) errors.startTime = "该时间在所选时区不存在（夏令时跳变），请调整";
  }

  let endMs = null;
  const endTimeRaw = String(fields.endTime ?? "").trim();
  const endDateRaw = String(fields.endDate ?? "").trim();
  if (endTimeRaw) {
    const endTime = parseTimeInput(endTimeRaw);
    const endDate = endDateRaw ? parseDateInput(endDateRaw) : date;
    if (!endTime) errors.endTime = "请填写有效的结束时间";
    else if (!endDate) errors.endDate = "请选择有效的结束日期";
    else if (endDate.y < YEAR_MIN || endDate.y > YEAR_MAX) errors.endDate = `日期需在 ${YEAR_MIN}–${YEAR_MAX} 年之间`;
    else if (zoneOk && Number.isFinite(startMs)) {
      endMs = zonedWallToUtc({ ...endDate, ...endTime }, zone);
      if (!Number.isFinite(endMs)) {
        errors.endTime = "结束时间在所选时区不存在（夏令时跳变），请调整";
        endMs = null;
      } else if (endMs < startMs) {
        errors.endTime = "结束时间早于开始时间";
        endMs = null;
      } else if (endMs === startMs) {
        errors.endTime = "结束时间必须晚于开始时间";
        endMs = null;
      }
    }
  } else if (endDateRaw && endDateRaw !== String(fields.date ?? "").trim()) {
    errors.endTime = "设置了不同的结束日期时，请填写结束时间";
  }

  let remindMinutes = null;
  const remindRaw = String(fields.remind ?? "none");
  if (remindRaw !== "none") {
    const minutes = Number(remindRaw);
    if (!Number.isInteger(minutes) || minutes < 0 || minutes > MAX_REMIND_MINUTES) errors.remind = "请选择提醒时间";
    else remindMinutes = minutes;
  }

  const note = String(fields.note ?? "").replace(/\s+$/u, "");
  if (note.length > LIMITS.note) errors.note = `备注最多 ${LIMITS.note} 个字符`;
  const link = String(fields.link ?? "").trim();
  if (link) {
    if (link.length > LIMITS.link) errors.link = "链接过长";
    else {
      let protocol = "";
      try {
        protocol = new URL(link).protocol;
      } catch {
        protocol = "";
      }
      if (protocol !== "http:" && protocol !== "https:") errors.link = "链接需以 http:// 或 https:// 开头";
    }
  }

  const ok = Object.keys(errors).length === 0;
  const preview = Number.isFinite(startMs)
    ? {
        startMs,
        endMs,
        zone,
        fireAt: remindMinutes == null ? null : startMs - remindMinutes * MINUTE,
        reminderPassed: remindMinutes != null && startMs - remindMinutes * MINUTE <= now,
      }
    : null;
  return {
    ok,
    errors,
    preview,
    value: ok ? { title, startMs, endMs, timeZone: zone, remindMinutes, note, link } : null,
  };
}

function sanitizeDraft(raw) {
  if (!isPlainObject(raw) || !isPlainObject(raw.fields)) return null;
  const fields = {};
  for (const name of FIELD_NAMES) {
    const value = raw.fields[name];
    fields[name] = typeof value === "string" ? value.slice(0, 4096) : "";
  }
  if (!fields.timeZone) fields.timeZone = localTimeZone();
  if (!fields.remind) fields.remind = String(DEFAULT_REMIND);
  return {
    mode: raw.mode === "edit" ? "edit" : "create",
    eventId: typeof raw.eventId === "string" ? raw.eventId : null,
    fields,
  };
}

function fieldsEqual(a, b) {
  return FIELD_NAMES.every((name) => (a[name] ?? "") === (b[name] ?? ""));
}

/** 恢复的草稿始终视为未保存内容，避免连续两次更新时丢失。 */
function isEditorDirty(editor) {
  return Boolean(editor) && (editor.restored || !fieldsEqual(editor.fields, editor.initial));
}

// ---------------------------------------------------------------------------
// 跨实例协调：同一存储键的写入互斥 + 变更信号
// ---------------------------------------------------------------------------

/** 锁名与信号频道名：按插件 id 与存储键区分。Web Locks / BroadcastChannel 本身按源隔离。 */
function coordinationName(pluginId) {
  return `ccgui-plugin:${pluginId}:${STORAGE_KEY}`;
}

function defaultLockManager() {
  try {
    const locks = globalThis.navigator?.locks;
    return locks && typeof locks.request === "function" ? locks : null;
  } catch {
    return null;
  }
}

function openChangeChannel(name) {
  try {
    if (typeof BroadcastChannel !== "function") return null;
    const channel = new BroadcastChannel(name);
    // 非浏览器运行时（如 Node 测试）里不让信号通道阻止进程退出；浏览器的 BroadcastChannel 没有 unref。
    if (typeof channel.unref === "function") channel.unref();
    return channel;
  } catch {
    return null;
  }
}

/** 无 Web Locks 时的降级：本模块实例内按锁名串行，只覆盖同一 JS 环境里的多个日历实例。 */
const localLockTails = new Map();

/**
 * 在排他锁内执行 task（读-合并-写）。task 的错误原样抛出：不在锁内重试，也不重复写入。
 * Web Locks 等锁超过 LOCK_WAIT_MS 时放弃本次写入并报错。
 */
function withExclusiveLock(locks, name, task) {
  if (locks) {
    const options = { mode: "exclusive" };
    if (typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function") {
      options.signal = AbortSignal.timeout(LOCK_WAIT_MS);
    }
    let acquired = false;
    return locks.request(name, options, () => {
      acquired = true;
      return task();
    }).catch((error) => {
      if (!acquired && options.signal?.aborted) throw new Error("其它窗口正在保存日历，等待超时，请稍后重试");
      throw error;
    });
  }
  const previous = localLockTails.get(name) ?? Promise.resolve();
  const run = previous.then(() => task());
  const tail = run.then(() => {}, () => {});
  localLockTails.set(name, tail);
  void tail.then(() => {
    if (localLockTails.get(name) === tail) localLockTails.delete(name);
  });
  return run;
}

// ---------------------------------------------------------------------------
// 状态仓库：存储读写队列、调度与提醒
// ---------------------------------------------------------------------------

/**
 * options（测试注入用，生产由 activate 传 name）：
 *   name：锁名/频道名；locks：undefined=navigator.locks，null=模块内队列，或自定义 LockManager；
 *   broadcast：false 关闭变更信号（只靠周期/前台重读）。
 */
function createCalendarStore(storage, options = {}) {
  const clock = () => Date.now();
  const coordName = options.name ?? coordinationName("event-calendar");
  const locks = options.locks === undefined ? defaultLockManager() : options.locks;
  const broadcastEnabled = options.broadcast !== false;
  let channel = null;
  let data = emptyState();
  let meta = { phase: "loading", loadError: null, readOnly: null, foreignCount: 0, writeError: null, saving: false, frozen: false, notice: null };
  const today = localParts(clock());
  let ui = { monthY: today.y, monthM: today.mo, selected: { y: today.y, mo: today.mo, d: today.d }, focusId: null, focusSeq: 0, editor: null };
  let clockNow = clock();
  let minute = Math.floor(clockNow / MINUTE);
  let agenda = computeAgenda(data, clockNow);
  let agendaSig = "";
  let status = null;
  let statusSig = "";
  let view = null;
  let viewDirty = true;
  const listeners = new Set();
  const pulseUntil = new Map();
  const claimRetryAt = new Map();
  let claimInFlight = false;
  let queue = Promise.resolve();
  let disposed = false;
  let started = false;
  let timer = null;
  let syncTimer = null;
  let draftPersisted = false;
  let loadGeneration = 0;

  const notify = () => {
    for (const listener of [...listeners]) {
      try {
        listener();
      } catch (error) {
        console.error("[event-calendar] listener failed", error);
      }
    }
  };
  const setMeta = (patch) => {
    meta = { ...meta, ...patch };
    viewDirty = true;
  };
  const setUi = (patch) => {
    ui = { ...ui, ...patch };
    viewDirty = true;
  };
  const enqueue = (task) => {
    const run = queue.then(task);
    queue = run.catch(() => {});
    return run;
  };
  const canWrite = () => meta.phase === "ready" && !meta.readOnly && !meta.frozen && !disposed;

  function computeStatus() {
    const base = { tone: "muted", text: "", title: "", targetId: null, reminderKey: null, extra: 0, pulse: false, busy: meta.frozen || meta.saving, countdownTo: null, announce: "" };
    if (meta.phase === "loading") return { ...base, text: "日历加载中…", title: "事件日历正在读取数据" };
    if (meta.phase === "error") {
      return { ...base, tone: "error", text: "日历读取失败", title: `事件日历读取失败：${meta.loadError}。点击打开日历重试。` };
    }
    if (agenda.due.length > 0) {
      const first = agenda.due[0];
      const ev = first.event;
      // 闪烁与读屏播报只属于成功领取该提醒的实例；其它实例只显示同一待确认状态。
      const pulsing = agenda.due.find((r) => (pulseUntil.get(r.key) ?? 0) > clockNow);
      return {
        ...base,
        tone: "alert",
        text: `${ev.title} · ${reminderText(first, clockNow, "second")}`,
        title: `提醒：${ev.title}\n${fmtLocalRange(ev.startMs, ev.endMs, clockNow)}（${localOffsetLabel(ev.startMs)}）\n点击在日历中查看，点 ✓ 确认提醒`,
        targetId: ev.id,
        reminderKey: first.key,
        extra: agenda.due.length - 1,
        pulse: Boolean(pulsing),
        countdownTo: first.phase === "before" ? ev.startMs : first.phase === "ongoing" ? ev.endMs : null,
        announce: pulsing ? `事件提醒：${pulsing.event.title}` : "",
      };
    }
    if (agenda.ongoing) {
      const ev = agenda.ongoing;
      return {
        ...base,
        tone: "active",
        text: `进行中 · ${ev.title} · 剩余 ${formatDuration(ev.endMs - clockNow, "second")}`,
        title: `${ev.title}\n${fmtLocalRange(ev.startMs, ev.endMs, clockNow)}（${localOffsetLabel(ev.startMs)}）\n点击在日历中查看`,
        targetId: ev.id,
        countdownTo: ev.endMs,
      };
    }
    if (agenda.next) {
      const ev = agenda.next;
      return {
        ...base,
        tone: "normal",
        text: `${ev.title} · ${formatDuration(ev.startMs - clockNow, "second")}后`,
        title: `下一个安排：${ev.title}\n${fmtLocalRange(ev.startMs, ev.endMs, clockNow)}（${localOffsetLabel(ev.startMs)}）\n点击在日历中查看`,
        targetId: ev.id,
        countdownTo: ev.startMs,
      };
    }
    return { ...base, text: "暂无安排", title: "事件日历：没有即将开始的安排。点击打开日历。" };
  }

  const isVisible = () => typeof document === "undefined" || document.visibilityState !== "hidden";

  /**
   * 到期提醒的首次主动提示（状态栏闪烁 + 读屏播报）。在锁内重读共享存储：只有成功把 shown[key]
   * 写入存储的实例才提示，已被其它实例领取或已确认的只合并状态。本地状态只在写入成功后更新；
   * 失败则 CLAIM_RETRY_MS 后重试。提醒本身始终按「到期且未确认」显示，与领取结果无关。
   * 只有可见的实例领取，避免提示落在看不见的后台窗口；回到前台时再领取。
   */
  function claimDue(due) {
    if (claimInFlight || !canWrite() || !isVisible()) return;
    const keys = due
      .map((r) => r.key)
      .filter((key) => data.shown[key] === undefined && (claimRetryAt.get(key) ?? 0) <= clockNow);
    if (keys.length === 0) return;
    claimInFlight = true;
    let claimed = [];
    commit((base) => {
      // 等锁期间情况可能已变：锁内按真实时钟与当前可见性重新判断。转入后台时保持未领取（不写 shown、
      // 不闪烁），回到前台由 onVisible 再领取并提示一次；已确认或已不再到期的也不领取。
      if (!isVisible()) return base;
      const dueNow = new Set(computeAgenda(base, clock()).due.map((r) => r.key));
      claimed = keys.filter((key) => dueNow.has(key) && base.shown[key] === undefined && base.acks[key] === undefined);
      if (claimed.length === 0) return base;
      const t = clock();
      const shown = stampMap(base.shown);
      for (const key of claimed) shown[key] = t;
      return { ...base, shown };
    }, { quiet: true })
      .then(
        () => {
          const until = clock() + PULSE_MS;
          for (const key of claimed) pulseUntil.set(key, until);
          for (const key of keys) claimRetryAt.delete(key);
        },
        (error) => {
          const retryAt = clock() + CLAIM_RETRY_MS;
          for (const key of keys) claimRetryAt.set(key, retryAt);
          if (!disposed) console.warn("[event-calendar] reminder claim failed; will retry", errorText(error));
        },
      )
      .finally(() => {
        claimInFlight = false;
        if (!disposed) refresh();
      });
  }

  function refresh() {
    if (disposed) return;
    clockNow = clock();
    minute = Math.floor(clockNow / MINUTE);
    agenda = computeAgenda(data, clockNow);
    const dueKeys = new Set(agenda.due.map((r) => r.key));
    for (const key of claimRetryAt.keys()) if (!dueKeys.has(key)) claimRetryAt.delete(key);
    claimDue(agenda.due);
    for (const [key, until] of pulseUntil) if (until <= clockNow) pulseUntil.delete(key);
    const nextAgendaSig = [
      agenda.due.map((r) => `${r.key}:${r.phase}`).join(","),
      agenda.ongoing?.id ?? "",
      agenda.next?.id ?? "",
    ].join("|");
    if (nextAgendaSig !== agendaSig) {
      agendaSig = nextAgendaSig;
      viewDirty = true;
    }
    const nextStatus = computeStatus();
    const nextStatusSig = JSON.stringify(nextStatus);
    if (nextStatusSig !== statusSig) {
      statusSig = nextStatusSig;
      status = nextStatus;
    }
    if (viewDirty || !view) {
      view = { data, meta, ui, agenda };
      viewDirty = false;
    }
    notify();
    schedule();
  }

  function schedule() {
    if (disposed || !started) return;
    if (timer !== null) clearTimeout(timer);
    let wait = Math.min(MAX_TICK_MS, MINUTE - (clockNow % MINUTE));
    if (Number.isFinite(agenda.wakeAt)) wait = Math.min(wait, agenda.wakeAt - clockNow);
    if (status && status.countdownTo != null) wait = Math.min(wait, msUntilLabelChange(status.countdownTo, clockNow, "second"));
    for (const until of pulseUntil.values()) wait = Math.min(wait, until - clockNow);
    for (const at of claimRetryAt.values()) wait = Math.min(wait, at - clockNow);
    timer = setTimeout(() => {
      timer = null;
      refresh();
    }, Math.max(MIN_TICK_MS, wait));
  }

  /**
   * 写入事务：在跨实例排他锁内「重读存储 → 与内存合并 → 修改 → 写入」，成功后才更新界面并发变更信号。
   * 两个实例不会基于同一份旧快照各写一次而互相覆盖。mutate 返回原 base 表示无需写入（只合并远端）。
   * mutate 或 set 失败直接抛出：不在锁内重试，也不重复写入。quiet：后台领取提醒，不显示保存中/错误条。
   */
  function commit(mutate, { quiet = false } = {}) {
    if (disposed) return Promise.reject(new Error("事件日历已卸载"));
    if (meta.phase !== "ready") return Promise.reject(new Error("日历尚未加载完成"));
    if (meta.readOnly) return Promise.reject(new Error(meta.readOnly));
    if (meta.frozen) return Promise.reject(new Error("CC GUI 正在更新插件，请稍后再试"));
    return enqueue(async () => {
      if (disposed) throw new Error("事件日历已卸载");
      if (!quiet) {
        setMeta({ saving: true });
        refresh();
      }
      try {
        const { next, wrote } = await withExclusiveLock(locks, coordName, async () => {
          if (disposed) throw new Error("事件日历已卸载");
          const remote = sanitizeState(await storage.get(STORAGE_KEY));
          if (remote.readOnly) {
            // 其它窗口刚写入了无法识别/更新版本的数据：转只读，绝不覆盖。
            if (!disposed) setMeta({ readOnly: remote.readOnly });
            throw new Error(remote.readOnly);
          }
          const base = mergeStates(data, remote.state, clock());
          const mutated = mutate(base);
          if (mutated === base) return { next: base, wrote: false };
          const result = normalizeState(mutated, clock());
          await storage.set(STORAGE_KEY, serializeState(result));
          return { next: result, wrote: true };
        });
        if (wrote) signalChange();
        if (!disposed) {
          data = mergeStates(data, next, clock());
          setMeta(quiet ? { foreignCount: data.foreign.length } : { writeError: null, foreignCount: data.foreign.length });
        }
        return next;
      } catch (error) {
        if (!disposed && !quiet) setMeta({ writeError: `保存失败：${errorText(error)}` });
        throw error;
      } finally {
        if (!disposed) {
          if (!quiet) setMeta({ saving: false });
          refresh();
        }
      }
    });
  }

  /** 通知同源的其它实例重读存储；消息不含任何日程内容。 */
  function signalChange() {
    if (!channel) return;
    try {
      channel.postMessage({ type: "changed" });
    } catch (error) {
      console.warn("[event-calendar] change signal failed", errorText(error));
    }
  }

  const onRemoteChange = (event) => {
    if (event?.data?.type === "changed") void syncFromStorage();
  };

  function load() {
    const generation = ++loadGeneration;
    setMeta({ phase: "loading", loadError: null });
    refresh();
    return enqueue(async () => {
      try {
        const raw = await storage.get(STORAGE_KEY);
        const draftRaw = await storage.get(DRAFT_KEY);
        if (disposed || generation !== loadGeneration) return;
        const result = sanitizeState(raw);
        data = normalizeState(result.state, clock());
        setMeta({ phase: "ready", readOnly: result.readOnly, foreignCount: data.foreign.length, loadError: null });
        const draft = sanitizeDraft(draftRaw);
        if (draft && !ui.editor) {
          const exists = draft.mode !== "edit" || data.events.some((ev) => ev.id === draft.eventId);
          setUi({
            editor: {
              mode: exists ? draft.mode : "create",
              eventId: exists ? draft.eventId : null,
              fields: draft.fields,
              initial: draft.fields,
              submitted: false,
              saving: false,
              error: null,
              restored: true,
            },
          });
        }
        if (draftRaw != null) {
          try {
            await storage.delete(DRAFT_KEY);
          } catch (error) {
            console.warn("[event-calendar] failed to clear restored draft", error);
          }
        }
      } catch (error) {
        if (disposed || generation !== loadGeneration) return;
        setMeta({ phase: "error", loadError: errorText(error) });
      } finally {
        if (!disposed && generation === loadGeneration) refresh();
      }
    });
  }

  function syncFromStorage() {
    if (disposed) return Promise.resolve();
    if (meta.phase === "error") return load();
    if (meta.phase !== "ready") return Promise.resolve();
    return enqueue(async () => {
      const remote = sanitizeState(await storage.get(STORAGE_KEY));
      if (disposed || remote.readOnly) return;
      const merged = mergeStates(data, remote.state, clock());
      if (stateFingerprint(merged) !== stateFingerprint(data)) {
        data = merged;
        viewDirty = true;
        refresh();
      }
    }).catch((error) => {
      console.warn("[event-calendar] storage sync failed", error);
    });
  }

  const onVisible = () => {
    if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
    refresh();
    void syncFromStorage();
  };

  function editorFieldsFor(eventId, presetDay) {
    if (eventId) {
      const ev = data.events.find((item) => item.id === eventId);
      if (!ev) return null;
      const zone = isValidTimeZone(ev.timeZone) ? ev.timeZone : localTimeZone();
      const s = wallParts(ev.startMs, zone);
      const e = ev.endMs == null ? null : wallParts(ev.endMs, zone);
      return {
        title: ev.title,
        date: dateKey(s),
        startTime: fmtHm(s),
        endDate: e ? dateKey(e) : dateKey(s),
        endTime: e ? fmtHm(e) : "",
        timeZone: zone,
        remind: ev.remindMinutes == null ? "none" : String(ev.remindMinutes),
        note: ev.note,
        link: ev.link,
      };
    }
    const day = presetDay ?? ui.selected;
    const nowParts = localParts(clockNow);
    let startTime = "09:00";
    if (sameDay(day, nowParts)) {
      const nextHour = new Date(clockNow);
      nextHour.setMinutes(0, 0, 0);
      nextHour.setHours(nextHour.getHours() + 1);
      if (sameDay(localParts(nextHour.getTime()), nowParts)) startTime = fmtHm(localParts(nextHour.getTime()));
    }
    return {
      title: "", date: dateKey(day), startTime, endDate: dateKey(day), endTime: "",
      timeZone: localTimeZone(), remind: String(DEFAULT_REMIND), note: "", link: "",
    };
  }

  function clearPersistedDraft() {
    if (!draftPersisted) return;
    draftPersisted = false;
    enqueue(() => storage.delete(DRAFT_KEY)).catch((error) => {
      console.warn("[event-calendar] failed to clear draft", error);
    });
  }

  const api = {
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getView: () => view,
    getStatus: () => status,
    getMinute: () => minute,
    getNow: () => clockNow,

    start() {
      if (started || disposed) return;
      started = true;
      if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
        document.addEventListener("visibilitychange", onVisible);
      }
      if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
        window.addEventListener("focus", onVisible);
      }
      if (broadcastEnabled) {
        channel = openChangeChannel(coordName);
        if (channel) channel.onmessage = onRemoteChange;
      }
      syncTimer = setInterval(() => {
        if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
        void syncFromStorage();
      }, SYNC_INTERVAL_MS);
      void load();
    },

    dispose() {
      if (disposed) return;
      disposed = true;
      if (timer !== null) clearTimeout(timer);
      if (syncTimer !== null) clearInterval(syncTimer);
      timer = null;
      syncTimer = null;
      if (typeof document !== "undefined" && typeof document.removeEventListener === "function") {
        document.removeEventListener("visibilitychange", onVisible);
      }
      if (typeof window !== "undefined" && typeof window.removeEventListener === "function") {
        window.removeEventListener("focus", onVisible);
      }
      if (channel) {
        channel.onmessage = null;
        try {
          channel.close();
        } catch {
          // 已关闭的频道无需处理。
        }
        channel = null;
      }
      listeners.clear();
      pulseUntil.clear();
      claimRetryAt.clear();
    },

    isDisposed: () => disposed,
    pendingTimers: () => ({ tick: timer !== null, sync: syncTimer !== null, channel: channel !== null }),
    coordination: () => ({ lock: locks ? "web-locks" : "module-queue", broadcast: channel !== null, name: coordName }),
    retryLoad: () => load(),
    sync: () => syncFromStorage(),
    flush: () => enqueue(async () => {}),
    refresh,

    // ---- 浏览与定位 ----
    shiftMonth(delta) {
      const d = new Date(ui.monthY, ui.monthM - 1 + delta, 1);
      setUi({ monthY: d.getFullYear(), monthM: d.getMonth() + 1 });
      refresh();
    },
    goToday() {
      const p = localParts(clock());
      setUi({ monthY: p.y, monthM: p.mo, selected: { y: p.y, mo: p.mo, d: p.d } });
      refresh();
    },
    selectDay(day) {
      setUi({ selected: { y: day.y, mo: day.mo, d: day.d }, monthY: day.y, monthM: day.mo });
      refresh();
    },
    locate(eventId) {
      const ev = data.events.find((item) => item.id === eventId);
      if (!ev) return false;
      const p = localParts(ev.startMs);
      setUi({ monthY: p.y, monthM: p.mo, selected: { y: p.y, mo: p.mo, d: p.d }, focusId: ev.id, focusSeq: ui.focusSeq + 1 });
      refresh();
      return true;
    },
    setNotice(text) {
      setMeta({ notice: text });
      refresh();
    },
    dismissWriteError() {
      setMeta({ writeError: null });
      refresh();
    },

    // ---- 编辑 ----
    openEditor(eventId = null, presetDay = null) {
      if (isEditorDirty(ui.editor)) {
        setUi({ editor: { ...ui.editor, error: "请先保存或取消当前正在编辑的事件" } });
        refresh();
        return false;
      }
      const fields = editorFieldsFor(eventId, presetDay);
      if (!fields) return false;
      setUi({
        editor: { mode: eventId ? "edit" : "create", eventId, fields, initial: fields, submitted: false, saving: false, error: null, restored: false },
      });
      refresh();
      return true;
    },
    updateEditor(patch) {
      if (!ui.editor || ui.editor.saving) return;
      const prev = ui.editor.fields;
      const fields = { ...prev, ...patch };
      // 结束日期仍等于开始日期时随开始日期联动；显式设置的结束日期不覆盖。
      if (patch.date !== undefined && patch.endDate === undefined && prev.endDate === prev.date) fields.endDate = patch.date;
      setUi({ editor: { ...ui.editor, fields, error: null } });
      refresh();
    },
    cancelEditor() {
      if (!ui.editor || ui.editor.saving) return;
      setUi({ editor: null });
      clearPersistedDraft();
      refresh();
    },
    async submitEditor() {
      const editor = ui.editor;
      if (!editor || editor.saving) return false;
      const result = validateForm(editor.fields, clock());
      if (!result.ok) {
        setUi({ editor: { ...editor, submitted: true, error: null } });
        refresh();
        return false;
      }
      if (!canWrite()) {
        setUi({ editor: { ...editor, submitted: true, error: meta.frozen ? "CC GUI 正在更新插件，请稍后保存" : meta.readOnly || "日历尚未加载完成" } });
        refresh();
        return false;
      }
      setUi({ editor: { ...editor, submitted: true, saving: true, error: null } });
      refresh();
      const value = result.value;
      let savedId = null;
      try {
        await commit((base) => {
          const t = clock();
          const prev = editor.eventId ? base.events.find((ev) => ev.id === editor.eventId) : null;
          const id = prev?.id ?? editor.eventId ?? newId();
          const updatedAt = Math.max(t, (prev?.updatedAt ?? 0) + 1, (base.tombstones[id] ?? 0) + 1);
          const ev = { id, ...value, createdAt: prev?.createdAt ?? t, updatedAt };
          savedId = id;
          const acks = stampMap(base.acks);
          const key = reminderKey(ev);
          // 保存时提醒时间已过：视为用户已知晓，不再补发这条提醒。
          if (key && fireAt(ev) <= t && acks[key] === undefined) acks[key] = t;
          const tombstones = stampMap(base.tombstones);
          delete tombstones[id];
          return { ...base, events: [...base.events.filter((item) => item.id !== id), ev], acks, tombstones };
        });
      } catch (error) {
        if (ui.editor && ui.editor.saving) {
          setUi({ editor: { ...editor, submitted: true, saving: false, error: `保存失败：${errorText(error)}` } });
          refresh();
        }
        return false;
      }
      setUi({ editor: null });
      clearPersistedDraft();
      if (savedId) api.locate(savedId);
      else refresh();
      return true;
    },

    async deleteEvent(eventId) {
      await commit((base) => {
        const t = clock();
        const prev = base.events.find((ev) => ev.id === eventId);
        const tombstones = stampMap(base.tombstones);
        tombstones[eventId] = Math.max(t, prev?.updatedAt ?? 0);
        return { ...base, events: base.events.filter((ev) => ev.id !== eventId), tombstones };
      });
      if (ui.editor && ui.editor.eventId === eventId) {
        setUi({ editor: null });
        clearPersistedDraft();
      }
      if (ui.focusId === eventId) setUi({ focusId: null });
      refresh();
    },

    async acknowledge(keys) {
      const list = (Array.isArray(keys) ? keys : [keys]).filter(Boolean);
      if (list.length === 0) return;
      await commit((base) => {
        const t = clock();
        const acks = stampMap(base.acks);
        for (const key of list) if (acks[key] === undefined) acks[key] = t;
        return { ...base, acks };
      });
      for (const key of list) pulseUntil.delete(key);
      refresh();
    },

    // ---- 宿主更新/重载前的安全收尾（registerUpdateCloseHandler） ----
    async prepareForUpdate(signal) {
      signal?.throwIfAborted?.();
      setMeta({ frozen: true });
      refresh();
      await enqueue(async () => {});
      signal?.throwIfAborted?.();
      const editor = ui.editor;
      if (meta.phase === "ready" && isEditorDirty(editor)) {
        await enqueue(() => storage.set(DRAFT_KEY, { savedAt: clock(), mode: editor.mode, eventId: editor.eventId, fields: editor.fields }));
        draftPersisted = true;
      }
      signal?.throwIfAborted?.();
    },
    resumeAfterUpdate() {
      if (!meta.frozen) return;
      setMeta({ frozen: false });
      refresh();
    },
  };

  refresh();
  return api;
}

// ---------------------------------------------------------------------------
// 界面
// ---------------------------------------------------------------------------

function createViews(React, store, actions) {
  const { createElement: h, useEffect, useMemo, useRef, useState, useSyncExternalStore } = React;
  const useView = () => useSyncExternalStore(store.subscribe, store.getView, store.getView);
  const useMinute = () => useSyncExternalStore(store.subscribe, store.getMinute, store.getMinute);
  const useStatus = () => useSyncExternalStore(store.subscribe, store.getStatus, store.getStatus);

  const icon = (shapes) => function EventCalendarIcon({ className }) {
    return h(
      "svg",
      {
        className: cx("evcal-icon", className), viewBox: "0 0 24 24", fill: "none", stroke: "currentColor",
        strokeWidth: 2, strokeLinecap: "round", strokeLinejoin: "round", "aria-hidden": "true", focusable: "false",
      },
      ...shapes.map(([tag, attrs], i) => h(tag, { key: i, ...attrs })),
    );
  };
  const CalendarIcon = icon([
    ["rect", { x: 3, y: 5, width: 18, height: 16, rx: 2 }],
    ["path", { d: "M8 3v4M16 3v4M3 10h18" }],
    ["path", { d: "M8 14h2M14 14h2M8 17.5h2" }],
  ]);
  const BellIcon = icon([
    ["path", { d: "M12 3a5 5 0 0 0-5 5v3.6L5.2 15.4A1 1 0 0 0 6.1 17h11.8a1 1 0 0 0 .9-1.6L17 11.6V8a5 5 0 0 0-5-5z" }],
    ["path", { d: "M10 20a2 2 0 0 0 4 0" }],
  ]);
  const CheckIcon = icon([["path", { d: "M5 12.5l4.5 4.5L19 7" }]]);
  const ChevronLeft = icon([["path", { d: "M15 6l-6 6 6 6" }]]);
  const ChevronRight = icon([["path", { d: "M9 6l6 6-6 6" }]]);
  const PlusIcon = icon([["path", { d: "M12 5v14M5 12h14" }]]);
  const CopyIcon = icon([
    ["rect", { x: 9, y: 9, width: 11, height: 11, rx: 2 }],
    ["path", { d: "M5 15V6a2 2 0 0 1 2-2h9" }],
  ]);

  // ---- 状态栏 ----
  function StatusChip() {
    const st = useStatus();
    if (!st) return null;
    const onOpen = () => {
      if (st.targetId) store.locate(st.targetId);
      actions.openCalendar();
    };
    const onAck = (event) => {
      event.stopPropagation();
      if (!st.reminderKey) return;
      store.acknowledge(st.reminderKey).catch((error) => console.warn("[event-calendar] acknowledge failed", error));
    };
    const MainIcon = st.tone === "alert" ? BellIcon : CalendarIcon;
    return h(
      "span",
      { className: cx("evcal-chip", `evcal-chip--${st.tone}`, st.pulse && "evcal-chip--pulse"), "data-event-calendar-status": st.tone },
      h(
        "button",
        { type: "button", className: "evcal-chip__main", onClick: onOpen, title: st.title, "aria-label": `事件日历：${st.text}。打开日历` },
        h(MainIcon, { className: "evcal-chip__icon" }),
        h("span", { className: "evcal-chip__text" }, st.text),
        st.extra > 0 ? h("span", { className: "evcal-chip__badge", "aria-hidden": "true" }, `+${st.extra}`) : null,
      ),
      st.tone === "alert"
        ? h(
            "button",
            {
              type: "button", className: "evcal-chip__ack", onClick: onAck, disabled: st.busy,
              "aria-label": `确认提醒：${st.text}`, title: "知道了（确认提醒）",
            },
            h(CheckIcon, { className: "evcal-chip__icon" }),
          )
        : null,
      h("span", { className: "evcal-sr-only", role: "status", "aria-live": "polite" }, st.announce),
    );
  }

  // ---- 页签 ----
  function Button({ variant = "secondary", size, className, children, ...rest }) {
    return h("button", { type: "button", className: cx("evcal-btn", `evcal-btn--${variant}`, size === "sm" && "evcal-btn--sm", className), ...rest }, children);
  }

  function useCopy() {
    const [state, setState] = useState("idle");
    const timerRef = useRef(null);
    useEffect(() => () => {
      if (timerRef.current !== null) clearTimeout(timerRef.current);
    }, []);
    const copy = (text) => {
      const done = (next) => {
        setState(next);
        if (timerRef.current !== null) clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => {
          timerRef.current = null;
          setState("idle");
        }, COPY_FEEDBACK_MS);
      };
      try {
        const clipboard = typeof navigator !== "undefined" ? navigator.clipboard : null;
        if (!clipboard || typeof clipboard.writeText !== "function") throw new Error("clipboard unavailable");
        clipboard.writeText(text).then(() => done("copied"), () => done("failed"));
      } catch {
        done("failed");
      }
    };
    return [state, copy];
  }

  function LinkRow({ link }) {
    const [state, copy] = useCopy();
    const label = state === "copied" ? "已复制" : state === "failed" ? "复制失败" : "复制链接";
    return h(
      "div",
      { className: "evcal-link" },
      h("span", { className: "evcal-link__text", title: link }, link),
      h(
        "button",
        { type: "button", className: "evcal-icon-btn", onClick: () => copy(link), "aria-label": label, title: label },
        h(state === "copied" ? CheckIcon : CopyIcon, { className: "evcal-icon--sm" }),
      ),
    );
  }

  function EventCard({ ev, state, now, focused, focusSeq, disabled }) {
    const [confirming, setConfirming] = useState(false);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState(null);
    const ref = useRef(null);
    useEffect(() => {
      if (!focused || !ref.current) return;
      if (typeof ref.current.scrollIntoView === "function") ref.current.scrollIntoView({ block: "nearest", behavior: "smooth" });
    }, [focused, focusSeq]);
    const timing = eventTiming(ev, now);
    const localZone = localTimeZone();
    const showZone = isValidTimeZone(ev.timeZone) && ev.timeZone !== localZone &&
      zoneOffsetMs(ev.startMs, ev.timeZone) !== -new Date(ev.startMs).getTimezoneOffset() * MINUTE;
    const remove = async () => {
      setBusy(true);
      setError(null);
      try {
        await store.deleteEvent(ev.id);
      } catch (err) {
        setError(`删除失败：${errorText(err)}`);
        setBusy(false);
      }
    };
    return h(
      "article",
      { ref, className: cx("evcal-card", focused && "evcal-card--focused", `evcal-card--${timing.kind}`), "data-event-id": ev.id },
      focused ? h("span", { key: focusSeq, className: "evcal-card__flash", "aria-hidden": "true" }) : null,
      h(
        "div",
        { className: "evcal-card__head" },
        h("h4", { className: "evcal-card__title" }, ev.title),
        h("span", { className: cx("evcal-badge", `evcal-badge--${timing.kind}`) }, timing.text),
      ),
      h("div", { className: "evcal-card__time" }, `${fmtLocalRange(ev.startMs, ev.endMs, now)}（${localOffsetLabel(ev.startMs)}）`),
      h(
        "div",
        { className: "evcal-card__meta" },
        showZone ? h("span", null, `${ev.timeZone} ${fmtZoneRange(ev.startMs, ev.endMs, ev.timeZone)}`) : null,
        h("span", null, fmtUtcRange(ev.startMs, ev.endMs)),
        h("span", null, `提醒：${reminderSummary(ev, state, now)}`),
      ),
      ev.note ? h("p", { className: "evcal-card__note" }, ev.note) : null,
      ev.link ? h(LinkRow, { link: ev.link }) : null,
      error ? h("div", { className: "evcal-inline-error", role: "alert" }, error) : null,
      confirming
        ? h(
            "div",
            { className: "evcal-confirm", role: "group", "aria-label": "确认删除" },
            h("span", { className: "evcal-confirm__text" }, `删除「${ev.title}」？删除后无法恢复。`),
            h(Button, { variant: "danger", size: "sm", onClick: remove, disabled: busy || disabled }, busy ? "删除中…" : "删除"),
            h(Button, { variant: "ghost", size: "sm", onClick: () => setConfirming(false), disabled: busy, autoFocus: true }, "取消"),
          )
        : h(
            "div",
            { className: "evcal-card__actions" },
            h(Button, { variant: "ghost", size: "sm", onClick: () => store.openEditor(ev.id), disabled }, "编辑"),
            h(Button, { variant: "ghost", size: "sm", className: "evcal-btn--danger-text", onClick: () => setConfirming(true), disabled }, "删除"),
          ),
    );
  }

  function Field({ label, htmlFor, error, hint, children, wide }) {
    return h(
      "div",
      { className: cx("evcal-field", wide && "evcal-field--wide") },
      h("label", { className: "evcal-field__label", htmlFor }, label),
      children,
      error ? h("div", { className: "evcal-field__error", id: `${htmlFor}-error` }, error) : hint ? h("div", { className: "evcal-field__hint" }, hint) : null,
    );
  }

  function EditorForm({ editor, now, disabled }) {
    const zones = useMemo(() => supportedZones(), []);
    const localZone = localTimeZone();
    const f = editor.fields;
    const result = validateForm(f, now);
    const errors = editor.submitted ? result.errors : {};
    const lock = disabled || editor.saving;
    // 约 400 个时区选项只在时区相关输入变化时重建，逐字输入不重复生成。
    const zoneOptionElements = useMemo(() => {
      const first = [localZone, f.timeZone, "UTC"].filter((z, i, all) => z && all.indexOf(z) === i);
      return [...first, ...zones.filter((z) => !first.includes(z))]
        .map((zone) => h("option", { key: zone, value: zone }, zone === localZone ? `${zone}（本地）` : zone));
    }, [zones, localZone, f.timeZone]);
    const remindOptions = REMIND_CHOICES.some((c) => c.value === f.remind) || f.remind === "none"
      ? REMIND_CHOICES
      : [...REMIND_CHOICES, { value: f.remind, label: remindLabel(Number(f.remind)) }];
    const input = (name, props = {}) => ({
      id: `evcal-${name}`,
      name,
      value: f[name] ?? "",
      disabled: lock,
      onChange: (event) => store.updateEditor({ [name]: event.target.value }),
      "aria-invalid": errors[name] ? "true" : undefined,
      "aria-describedby": errors[name] ? `evcal-${name}-error` : undefined,
      ...props,
    });
    const onSubmit = (event) => {
      event.preventDefault();
      void store.submitEditor();
    };
    const onKeyDown = (event) => {
      if (event.key === "Escape" && !editor.saving) {
        event.stopPropagation();
        store.cancelEditor();
      }
    };
    const preview = result.preview;
    let previewBlock = null;
    if (preview) {
      const lines = [
        `本地：${fmtLocalRange(preview.startMs, preview.endMs, now)}（${localZone} ${localOffsetLabel(preview.startMs)}）`,
        fmtUtcRange(preview.startMs, preview.endMs),
      ];
      if (preview.zone !== localZone) lines.unshift(`${preview.zone}：${fmtZoneRange(preview.startMs, preview.endMs, preview.zone)}（${zoneOffsetLabel(preview.startMs, preview.zone)}）`);
      if (preview.fireAt != null) {
        lines.push(preview.reminderPassed
          ? "提醒时间已过，保存后不会再提醒这次安排"
          : `将在 ${fmtLocalRange(preview.fireAt, null, now)} 提醒`);
      }
      previewBlock = h("div", { className: "evcal-preview", "aria-live": "polite" }, ...lines.map((line, i) => h("div", { key: i }, line)));
    }
    const zoneHint = f.timeZone === localZone
      ? `本地时区 ${localZone}（${localOffsetLabel(now)}）`
      : `本地时区为 ${localZone}（${localOffsetLabel(now)}）；按所选时区解释日期和时间`;
    return h(
      "form",
      { className: "evcal-editor", onSubmit, onKeyDown, noValidate: true, "aria-label": editor.mode === "edit" ? "编辑事件" : "新建事件" },
      h("h3", { className: "evcal-section-title" }, editor.mode === "edit" ? "编辑事件" : "新建事件"),
      editor.restored ? h("div", { className: "evcal-note" }, "已恢复插件更新前未保存的内容。") : null,
      h(
        "div",
        { className: "evcal-form-grid" },
        h(Field, { label: "标题", htmlFor: "evcal-title", error: errors.title, wide: true },
          h("input", input("title", { className: "evcal-input", type: "text", maxLength: LIMITS.title + 20, placeholder: "例如：项目评审会", autoFocus: true }))),
        h(Field, { label: "日期", htmlFor: "evcal-date", error: errors.date },
          h("input", input("date", { className: "evcal-input", type: "date", required: true }))),
        h(Field, { label: "开始时间", htmlFor: "evcal-startTime", error: errors.startTime },
          h("input", input("startTime", { className: "evcal-input", type: "time", required: true }))),
        h(Field, { label: "结束日期", htmlFor: "evcal-endDate", error: errors.endDate, hint: "默认与开始同一天" },
          h("input", input("endDate", { className: "evcal-input", type: "date" }))),
        h(Field, { label: "结束时间（可选）", htmlFor: "evcal-endTime", error: errors.endTime },
          h("input", input("endTime", { className: "evcal-input", type: "time" }))),
        h(Field, { label: "时区", htmlFor: "evcal-timeZone", error: errors.timeZone, hint: zoneHint, wide: true },
          h("select", input("timeZone", { className: "evcal-input evcal-select" }),
            ...zoneOptionElements)),
        h(Field, { label: "提醒", htmlFor: "evcal-remind", error: errors.remind },
          h("select", input("remind", { className: "evcal-input evcal-select" }),
            ...remindOptions.map((choice) => h("option", { key: choice.value, value: choice.value }, choice.label)))),
        h(Field, { label: "链接（可选）", htmlFor: "evcal-link", error: errors.link },
          h("input", input("link", { className: "evcal-input", type: "url", placeholder: "https://", maxLength: LIMITS.link }))),
        h(Field, { label: "备注（可选）", htmlFor: "evcal-note", error: errors.note, wide: true },
          h("textarea", input("note", { className: "evcal-input evcal-textarea", rows: 3, maxLength: LIMITS.note }))),
      ),
      previewBlock,
      editor.error ? h("div", { className: "evcal-inline-error", role: "alert" }, editor.error) : null,
      h(
        "div",
        { className: "evcal-editor__actions" },
        h(Button, { variant: "primary", type: "submit", disabled: lock }, editor.saving ? "保存中…" : "保存"),
        h(Button, { variant: "ghost", onClick: () => store.cancelEditor(), disabled: editor.saving }, "取消"),
      ),
    );
  }

  function ReminderBanner({ due, now, disabled }) {
    const [error, setError] = useState(null);
    const ack = (keys) => {
      setError(null);
      store.acknowledge(keys).catch((err) => setError(`确认失败：${errorText(err)}`));
    };
    return h(
      "section",
      { className: "evcal-reminders", "aria-label": "到期提醒" },
      h(
        "div",
        { className: "evcal-reminders__head" },
        h(BellIcon, { className: "evcal-icon--sm evcal-reminders__icon" }),
        h("span", { className: "evcal-reminders__title" }, `到期提醒（${due.length}）`),
        due.length > 1
          ? h(Button, { variant: "secondary", size: "sm", disabled, onClick: () => ack(due.map((r) => r.key)) }, "全部知道了")
          : null,
      ),
      h(
        "ul",
        { className: "evcal-reminders__list" },
        ...due.map((r) => h(
          "li",
          { key: r.key, className: "evcal-reminder" },
          h(
            "button",
            { type: "button", className: "evcal-reminder__main", onClick: () => store.locate(r.event.id), title: "在日历中定位" },
            h("span", { className: "evcal-reminder__title" }, r.event.title),
            h("span", { className: "evcal-reminder__when" }, `${reminderText(r, now, "minute")} · ${fmtLocalRange(r.event.startMs, r.event.endMs, now)}`),
          ),
          h(Button, { variant: "primary", size: "sm", disabled, onClick: () => ack(r.key), "aria-label": `知道了：${r.event.title}` }, "知道了"),
        )),
      ),
      error ? h("div", { className: "evcal-inline-error", role: "alert" }, error) : null,
    );
  }

  function MonthGrid({ ui, events, now }) {
    const cells = useMemo(() => buildMonthCells(ui.monthY, ui.monthM), [ui.monthY, ui.monthM]);
    const todayParts = localParts(now);
    const perCell = useMemo(() => cells.map((cell) => eventsBetween(events, cell.start, cell.end)), [cells, events]);
    return h(
      "div",
      { className: "evcal-grid", role: "grid", "aria-label": `${ui.monthY}年${ui.monthM}月` },
      h("div", { className: "evcal-grid__row evcal-grid__weekdays", role: "row" },
        ...GRID_WEEKDAYS.map((name) => h("div", { key: name, className: "evcal-grid__weekday", role: "columnheader" }, name))),
      ...[0, 1, 2, 3, 4, 5].map((row) => h(
        "div",
        { key: row, className: "evcal-grid__row", role: "row" },
        ...cells.slice(row * 7, row * 7 + 7).map((cell, i) => {
          const list = perCell[row * 7 + i];
          const isToday = sameDay(cell, todayParts);
          const isSelected = sameDay(cell, ui.selected);
          const label = `${cell.mo}月${cell.d}日 ${WEEKDAYS[cell.wd]}${isToday ? "（今天）" : ""}${list.length ? `，${list.length} 个安排` : ""}`;
          return h(
            "button",
            {
              key: dateKey(cell), type: "button", role: "gridcell",
              className: cx("evcal-day", !cell.inMonth && "evcal-day--outside", isToday && "evcal-day--today", isSelected && "evcal-day--selected", list.length > 0 && "evcal-day--busy"),
              "aria-selected": isSelected ? "true" : "false", "aria-current": isToday ? "date" : undefined, "aria-label": label,
              onClick: () => store.selectDay(cell),
              onDoubleClick: () => store.openEditor(null, cell),
            },
            h("span", { className: "evcal-day__num" }, cell.d),
            list.length > 0
              ? h(
                  "span",
                  { className: "evcal-day__events", "aria-hidden": "true" },
                  ...list.slice(0, 2).map((ev) => h("span", { key: ev.id, className: "evcal-day__pill" }, ev.title)),
                  list.length > 2 ? h("span", { className: "evcal-day__more" }, `+${list.length - 2}`) : null,
                  h("span", { className: "evcal-day__dot" }),
                )
              : null,
          );
        }),
      )),
    );
  }

  function Upcoming({ events, now }) {
    const list = events.filter((ev) => eventEnd(ev) > now).slice(0, 6);
    return h(
      "section",
      { className: "evcal-upcoming", "aria-label": "即将开始" },
      h("h3", { className: "evcal-section-title" }, "即将开始"),
      list.length === 0
        ? h("p", { className: "evcal-empty" }, "没有即将开始的安排。")
        : h(
            "ul",
            { className: "evcal-upcoming__list" },
            ...list.map((ev) => {
              const timing = eventTiming(ev, now);
              return h(
                "li",
                { key: ev.id },
                h(
                  "button",
                  { type: "button", className: "evcal-upcoming__item", onClick: () => store.locate(ev.id) },
                  h("span", { className: "evcal-upcoming__title" }, ev.title),
                  h("span", { className: "evcal-upcoming__when" }, fmtLocalRange(ev.startMs, ev.endMs, now)),
                  h("span", { className: cx("evcal-badge", `evcal-badge--${timing.kind}`) }, timing.text),
                ),
              );
            }),
          ),
    );
  }

  function DayPanel({ view, now, disabled }) {
    const { ui, data } = view;
    const day = ui.selected;
    const start = new Date(day.y, day.mo - 1, day.d).getTime();
    const end = new Date(day.y, day.mo - 1, day.d + 1).getTime();
    const list = eventsBetween(data.events, start, end);
    const dayParts = { ...day, wd: new Date(start).getDay() };
    const isToday = sameDay(day, localParts(now));
    return h(
      "section",
      { className: "evcal-dayview", "aria-label": "所选日期的安排" },
      h(
        "div",
        { className: "evcal-dayview__head" },
        h("h3", { className: "evcal-section-title" }, fmtDay(dayParts, dayParts.y !== localParts(now).y), isToday ? h("span", { className: "evcal-today-tag" }, "今天") : null),
        h(Button, { variant: "secondary", size: "sm", disabled, onClick: () => store.openEditor(null, day) }, h(PlusIcon, { className: "evcal-icon--sm" }), "添加"),
      ),
      list.length === 0
        ? h("p", { className: "evcal-empty" }, "这一天没有安排。")
        : h("div", { className: "evcal-dayview__list" }, ...list.map((ev) => h(EventCard, {
            key: ev.id, ev, state: data, now, disabled,
            focused: ui.focusId === ev.id, focusSeq: ui.focusSeq,
          }))),
    );
  }

  function CalendarTab() {
    const view = useView();
    const minute = useMinute();
    // 页签文案按分钟刷新：取本分钟最后一毫秒作“现在”，整分钟的起止时刻在本分钟内都与状态栏的向下取整一致
    // （否则分钟中段会同时出现卡片「23 小时后开始」和状态栏「22 小时 59 分后」）。
    const now = (minute + 1) * MINUTE - 1;
    const { meta, ui, data, agenda } = view;
    const disabled = meta.phase !== "ready" || Boolean(meta.readOnly) || meta.frozen;
    const localZone = localTimeZone();
    return h(
      "div",
      { className: "evcal-root", "data-event-calendar": "" },
      h(
        "header",
        { className: "evcal-header" },
        h("div", { className: "evcal-header__titles" },
          h("h2", { className: "evcal-title" }, h(CalendarIcon, { className: "evcal-icon--md" }), "事件日历"),
          h("div", { className: "evcal-subtitle" }, `本地时区：${localZone}（${localOffsetLabel(now)}）· 时间以 UTC 绝对时刻保存`)),
        h(Button, { variant: "primary", disabled, onClick: () => store.openEditor(null) }, h(PlusIcon, { className: "evcal-icon--sm" }), "新建事件"),
      ),
      meta.frozen ? h("div", { className: "evcal-note", role: "status" }, "CC GUI 正在更新或重载插件，日历暂时只读。") : null,
      meta.phase === "loading" ? h("div", { className: "evcal-note", role: "status" }, "正在读取日历…") : null,
      meta.phase === "error"
        ? h("div", { className: "evcal-inline-error", role: "alert" },
            `日历读取失败：${meta.loadError}`,
            h(Button, { variant: "secondary", size: "sm", onClick: () => void store.retryLoad() }, "重试"))
        : null,
      meta.readOnly ? h("div", { className: "evcal-inline-error", role: "alert" }, meta.readOnly) : null,
      meta.foreignCount > 0 ? h("div", { className: "evcal-note" }, `存储中有 ${meta.foreignCount} 条无法识别的记录，已原样保留但不显示。`) : null,
      meta.writeError
        ? h("div", { className: "evcal-inline-error", role: "alert" },
            meta.writeError,
            h(Button, { variant: "ghost", size: "sm", onClick: () => store.dismissWriteError() }, "关闭"))
        : null,
      meta.notice ? h("div", { className: "evcal-note", role: "status" }, meta.notice) : null,
      agenda.due.length > 0 ? h(ReminderBanner, { due: agenda.due, now, disabled }) : null,
      h(
        "div",
        { className: "evcal-layout" },
        h(
          "section",
          { className: "evcal-calendar", "aria-label": "月历" },
          h(
            "div",
            { className: "evcal-monthnav" },
            h("button", { type: "button", className: "evcal-icon-btn", onClick: () => store.shiftMonth(-1), "aria-label": "上个月", title: "上个月" }, h(ChevronLeft, { className: "evcal-icon--sm" })),
            h("span", { className: "evcal-monthnav__label", "aria-live": "polite" }, `${ui.monthY} 年 ${ui.monthM} 月`),
            h("button", { type: "button", className: "evcal-icon-btn", onClick: () => store.shiftMonth(1), "aria-label": "下个月", title: "下个月" }, h(ChevronRight, { className: "evcal-icon--sm" })),
            h(Button, { variant: "ghost", size: "sm", onClick: () => store.goToday() }, "今天"),
          ),
          h(MonthGrid, { ui, events: data.events, now }),
          h(Upcoming, { events: data.events, now }),
        ),
        h(
          "div",
          { className: "evcal-detail" },
          ui.editor ? h(EditorForm, { editor: ui.editor, now, disabled }) : null,
          h(DayPanel, { view, now, disabled }),
        ),
      ),
    );
  }

  return { CalendarIcon, StatusChip, CalendarTab };
}

// ---------------------------------------------------------------------------
// 插件入口
// ---------------------------------------------------------------------------

export default function activate(ctx) {
  // 本地桌面专用：Web 远程前端不注册入口、不启动计时器、不读写日历存储（宿主在 Web 端也不登记内置项）。
  if (ctx.host?.isWeb) return undefined;
  const store = createCalendarStore(ctx.storage, { name: coordinationName(ctx.pluginId || "event-calendar") });
  const actions = {
    openCalendar() {
      try {
        ctx.ui.openCenterTab();
        return true;
      } catch (error) {
        console.warn("[event-calendar] cannot open the calendar tab", error);
        store.setNotice(`暂时无法打开日历页签：${errorText(error)}`);
        return false;
      }
    },
  };
  const views = createViews(ctx.react, store, actions);

  ctx.ui.registerCenterTab({ title: () => "事件日历", icon: views.CalendarIcon, component: views.CalendarTab, order: 100 });
  ctx.ui.registerSidebarNav({ label: () => "事件日历", icon: views.CalendarIcon, order: 100, onOpen: () => void actions.openCalendar() });
  ctx.ui.registerStatusBarItem({ component: views.StatusChip, order: 100 });
  ctx.ui.registerUpdateCloseHandler({
    prepare: (signal) => store.prepareForUpdate(signal),
    resume: () => store.resumeAfterUpdate(),
  });

  store.start();
  return () => store.dispose();
}

/** 供目录内验证脚本使用的纯函数与仓库工厂（非函数导出，不会被宿主当作独立窗口渲染器）。 */
export const __testing = Object.freeze({
  STORAGE_KEY,
  DRAFT_KEY,
  MISSED_GRACE_MS,
  CLAIM_RETRY_MS,
  coordinationName,
  zonedWallToUtc,
  wallParts,
  parseDateInput,
  parseTimeInput,
  validateForm,
  sanitizeState,
  serializeState,
  mergeStates,
  computeAgenda,
  formatDuration,
  msUntilLabelChange,
  reminderKey,
  buildMonthCells,
  eventsBetween,
  createCalendarStore,
});
