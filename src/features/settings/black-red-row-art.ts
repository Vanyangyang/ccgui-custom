import { useSyncExternalStore } from "react";
import { ipc } from "@/lib/ipc";
import { isWeb } from "@/lib/platform";
import { readStoredJson, writeStored } from "@/lib/storage";
import {
  backdropImageDataToUrl,
  revokeBackdropObjectUrl,
} from "./backdrop";

/** Maximum number of local image paths persisted for black-red selected rows. */
export const BLACK_RED_ROW_IMAGES_MAX = 24;
/** Bounded LRU Blob URL cache size for loaded selected-row images. */
export const BLACK_RED_ROW_ART_CACHE_MAX = 10;
/** Maximum character length of one local filesystem path entry. */
const MAX_PATH_LENGTH = 4096;
/** Maximum fallback read attempts per selection switch if files went missing. */
const MAX_FALLBACK_ATTEMPTS = 3;

export const BLACK_RED_ROW_IMAGES_STORAGE_KEY = "ccgui-next.black-red-row-images:v1";

const DISALLOWED_SCHEME_RE = /^(?:https?|data|blob|file|javascript):/i;

export function normalizeBlackRedRowImagePath(value?: string | null): string {
  if (typeof value !== "string") return "";
  const trimmed = value.trim();
  if (!trimmed || trimmed.length > MAX_PATH_LENGTH) return "";
  if (/[\0\r\n]/.test(trimmed)) return "";
  if (DISALLOWED_SCHEME_RE.test(trimmed)) return "";
  return trimmed;
}

function dedupeKey(path: string): string {
  const slashed = path.replace(/\\/g, "/");
  // Windows drive-letter or UNC paths are case-insensitive.
  if (/^[a-z]:\//i.test(slashed) || slashed.startsWith("//")) {
    return slashed.toLowerCase();
  }
  return slashed;
}

export function normalizeBlackRedRowImages(input?: readonly unknown[] | null): string[] {
  if (!Array.isArray(input)) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of input) {
    if (typeof raw !== "string") continue;
    const normalized = normalizeBlackRedRowImagePath(raw);
    if (!normalized) continue;
    const key = dedupeKey(normalized);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(normalized);
    if (out.length >= BLACK_RED_ROW_IMAGES_MAX) break;
  }
  return out;
}

function rowImagesForConversation(
  paths: readonly string[],
  selectionKey: string,
): string[] {
  if (paths.length === 0) return [];

  // Normalize the order so importing the same files in another order does
  // not change their assignments. The conversation key seeds a fixed offset.
  const ordered = paths
    .map((path) => ({ path, key: dedupeKey(path) }))
    .sort((left, right) => left.key < right.key ? -1 : left.key > right.key ? 1 : 0)
    .map(({ path }) => path);
  let hash = 0x811c9dc5;
  for (let i = 0; i < selectionKey.length; i += 1) {
    hash = Math.imul(hash ^ selectionKey.charCodeAt(i), 0x01000193);
  }
  const offset = (hash >>> 0) % ordered.length;
  return [...ordered.slice(offset), ...ordered.slice(0, offset)];
}

export interface BlackRedRowArtSnapshot {
  images: readonly string[];
  presetActive: boolean;
  selectionKey: string | null;
  pickedPath: string | null;
  blobUrl: string;
}

function isBlackRedDomActive(): boolean {
  if (typeof document === "undefined") return false;
  return document.documentElement.dataset.themePreset === "black-red";
}

function isWebRuntime(): boolean {
  return isWeb;
}

let configuredImages: string[] = [];
let configuredKeys = new Set<string>();
let presetActive = isBlackRedDomActive();
let activeSelectionKey: string | null = null;
let activePickedPath: string | null = null;
let activeBlobUrl = "";
let loadToken = 0;

const blobCache = new Map<string, string>();
const inFlightLoads = new Map<string, Promise<string>>();
const failedPaths = new Set<string>();
const listeners = new Set<() => void>();

let snapshot: BlackRedRowArtSnapshot = {
  images: configuredImages,
  presetActive,
  selectionKey: activeSelectionKey,
  pickedPath: activePickedPath,
  blobUrl: activeBlobUrl,
};

function emit(): void {
  snapshot = {
    images: configuredImages,
    presetActive,
    selectionKey: activeSelectionKey,
    pickedPath: activePickedPath,
    blobUrl: activeBlobUrl,
  };
  listeners.forEach((listener) => listener());
}

function isRegistered(path: string): boolean {
  return configuredKeys.has(dedupeKey(path));
}

function touchCache(path: string): string | undefined {
  const existing = blobCache.get(path);
  if (existing === undefined) return undefined;
  blobCache.delete(path);
  blobCache.set(path, existing);
  return existing;
}

function putCache(path: string, url: string): void {
  const existing = blobCache.get(path);
  if (existing !== undefined) {
    if (existing !== url) revokeBackdropObjectUrl(existing);
    blobCache.delete(path);
    blobCache.set(path, url);
    return;
  }
  while (blobCache.size >= BLACK_RED_ROW_ART_CACHE_MAX) {
    let evictedKey: string | undefined;
    for (const candidate of blobCache.keys()) {
      if (candidate !== activePickedPath) {
        evictedKey = candidate;
        break;
      }
    }
    if (!evictedKey) {
      evictedKey = blobCache.keys().next().value;
    }
    if (!evictedKey) break;
    const evictedUrl = blobCache.get(evictedKey) ?? null;
    blobCache.delete(evictedKey);
    revokeBackdropObjectUrl(evictedUrl);
  }
  blobCache.set(path, url);
}

function evictAllBlobs(): void {
  for (const url of blobCache.values()) {
    revokeBackdropObjectUrl(url);
  }
  blobCache.clear();
}

function evictUnregisteredBlobs(): void {
  for (const [path, url] of blobCache.entries()) {
    if (!isRegistered(path)) {
      blobCache.delete(path);
      revokeBackdropObjectUrl(url);
    }
  }
}

function loadSingleRegisteredPath(path: string): Promise<string> {
  if (!isRegistered(path) || !presetActive || isWebRuntime()) {
    return Promise.resolve("");
  }
  const cached = touchCache(path);
  if (cached) return Promise.resolve(cached);

  const existing = inFlightLoads.get(path);
  if (existing) return existing;

  const promise = (async () => {
    const data = await ipc.readBackdropImage(path);
    const url = backdropImageDataToUrl(data);
    // Re-check registration & preset after async IPC resolves so stale/cleared
    // entries never leak Blob URLs into the cache.
    if (!isRegistered(path) || !presetActive || isWebRuntime()) {
      revokeBackdropObjectUrl(url);
      return "";
    }
    putCache(path, url);
    return url;
  })().finally(() => {
    inFlightLoads.delete(path);
  });

  inFlightLoads.set(path, promise);
  return promise;
}

async function resolveWithBoundedFallback(
  token: number,
  selectionKey: string,
  candidates: readonly string[],
): Promise<void> {
  const isCurrent = () => token === loadToken && activeSelectionKey === selectionKey && presetActive;

  for (const candidate of candidates) {
    if (!isCurrent()) return;
    activePickedPath = candidate;
    try {
      const url = await loadSingleRegisteredPath(candidate);
      if (!isCurrent()) return;
      if (!url || !isRegistered(candidate)) continue;
      activeBlobUrl = url;
      emit();
      return;
    } catch {
      if (!isCurrent()) return;
      failedPaths.add(dedupeKey(candidate));
    }
  }

  if (isCurrent()) {
    activePickedPath = null;
    activeBlobUrl = "";
    emit();
  }
}

function startSelectionPick(selectionKey: string): void {
  loadToken += 1;
  const token = loadToken;
  activeSelectionKey = selectionKey;

  if (!presetActive || isWebRuntime() || configuredImages.length === 0) {
    activePickedPath = null;
    if (activeBlobUrl !== "") {
      activeBlobUrl = "";
    }
    emit();
    return;
  }

  // Filter after ordering so a missing file never shifts another
  // conversation's preferred image.
  const candidates = rowImagesForConversation(configuredImages, selectionKey)
    .filter((path) => !failedPaths.has(dedupeKey(path)))
    .slice(0, MAX_FALLBACK_ATTEMPTS);
  const picked = candidates[0];
  if (!picked) {
    activePickedPath = null;
    activeBlobUrl = "";
    emit();
    return;
  }

  activePickedPath = picked;
  const cached = touchCache(picked);
  if (cached) {
    activeBlobUrl = cached;
    emit();
    return;
  }

  // Never keep the previous task's image visible while the newly selected task
  // loads asynchronously.
  activeBlobUrl = "";
  emit();
  void resolveWithBoundedFallback(token, selectionKey, candidates);
}

/**
 * Bind/refresh the currently selected sidebar row. Idempotent for the same
 * `selectionKey` so React re-renders, streaming chunks, status badges, and
 * StrictMode double-effects keep the assigned image without fetching again.
 */
export function activateBlackRedSelectedRow(selectionKey: string): void {
  const key = selectionKey.trim();
  if (!key) return;

  const domActive = isBlackRedDomActive();
  if (domActive !== presetActive) {
    presetActive = domActive;
    if (!presetActive) {
      loadToken += 1;
      activePickedPath = null;
      activeBlobUrl = "";
      evictAllBlobs();
      emit();
      return;
    }
  }

  if (!presetActive || isWebRuntime() || configuredImages.length === 0) {
    if (activeSelectionKey !== key || activeBlobUrl !== "") {
      activeSelectionKey = key;
      activePickedPath = null;
      activeBlobUrl = "";
      emit();
    }
    return;
  }

  // Same selected row already has a valid registered pick (loaded or in-flight).
  if (
    activeSelectionKey === key &&
    activePickedPath &&
    isRegistered(activePickedPath) &&
    !failedPaths.has(dedupeKey(activePickedPath))
  ) {
    if (!activeBlobUrl) {
      const cached = touchCache(activePickedPath);
      if (cached) {
        activeBlobUrl = cached;
        emit();
      }
    }
    return;
  }

  startSelectionPick(key);
}

export function readCachedBlackRedRowImages(): string[] {
  return (
    readStoredJson(BLACK_RED_ROW_IMAGES_STORAGE_KEY, (raw) =>
      Array.isArray(raw) ? normalizeBlackRedRowImages(raw) : null,
    ) ?? []
  );
}

export function applyBlackRedRowImages(
  input?: readonly string[] | null,
  persistCache = true,
): void {
  const next = normalizeBlackRedRowImages(input);
  if (persistCache) {
    writeStored(BLACK_RED_ROW_IMAGES_STORAGE_KEY, JSON.stringify(next));
  }

  const unchanged =
    next.length === configuredImages.length &&
    next.every((path, idx) => path === configuredImages[idx]);
  if (unchanged) return;

  configuredImages = next;
  configuredKeys = new Set(next.map(dedupeKey));
  failedPaths.clear();
  evictUnregisteredBlobs();

  if (configuredImages.length === 0) {
    loadToken += 1;
    activePickedPath = null;
    activeBlobUrl = "";
    evictAllBlobs();
    emit();
    return;
  }

  if (presetActive && activeSelectionKey) {
    startSelectionPick(activeSelectionKey);
    return;
  }

  activePickedPath = null;
  activeBlobUrl = "";
  emit();
}

export function notifyBlackRedRowArtThemeChanged(): void {
  const nextActive = isBlackRedDomActive();
  if (nextActive === presetActive) return;
  presetActive = nextActive;

  if (!presetActive) {
    loadToken += 1;
    activePickedPath = null;
    activeBlobUrl = "";
    evictAllBlobs();
    emit();
    return;
  }

  if (activeSelectionKey && configuredImages.length > 0) {
    startSelectionPick(activeSelectionKey);
  } else {
    emit();
  }
}

export interface ImportBlackRedRowImagesResult {
  images: string[];
  addedCount: number;
  failedCount: number;
  truncatedCount: number;
  duplicateCount: number;
  firstError: unknown | null;
}

/**
 * Validate user-selected local raster images through the existing Rust
 * `read_backdrop_image` command (magic bytes + 32 MB ceiling) sequentially so
 * memory stays bounded, deduplicating against existing paths and respecting the
 * 24-image cap.
 */
export async function validateAndImportBlackRedRowImages(
  existing: readonly string[],
  picked: readonly string[],
): Promise<ImportBlackRedRowImagesResult> {
  const base = normalizeBlackRedRowImages(existing);
  const seen = new Set(base.map(dedupeKey));
  const accepted = [...base];

  let addedCount = 0;
  let failedCount = 0;
  let truncatedCount = 0;
  let duplicateCount = 0;
  let firstError: unknown | null = null;

  for (const raw of picked) {
    const candidate = normalizeBlackRedRowImagePath(raw);
    if (!candidate) {
      failedCount += 1;
      if (firstError === null) firstError = new Error("backdrop.err.read_failed");
      continue;
    }
    const key = dedupeKey(candidate);
    if (seen.has(key)) {
      duplicateCount += 1;
      continue;
    }
    if (accepted.length >= BLACK_RED_ROW_IMAGES_MAX) {
      truncatedCount += 1;
      continue;
    }
    try {
      await ipc.readBackdropImage(candidate);
      seen.add(key);
      accepted.push(candidate);
      addedCount += 1;
    } catch (error) {
      failedCount += 1;
      if (firstError === null) firstError = error;
    }
  }

  return {
    images: accepted,
    addedCount,
    failedCount,
    truncatedCount,
    duplicateCount,
    firstError,
  };
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getSnapshot(): BlackRedRowArtSnapshot {
  return snapshot;
}

export function useBlackRedRowArtSnapshot(): BlackRedRowArtSnapshot {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/** Test-only hooks for deterministic unit testing and clean teardown. */
export function __resetBlackRedRowArtForTest(): void {
  loadToken += 1;
  configuredImages = [];
  configuredKeys = new Set();
  presetActive = isBlackRedDomActive();
  activeSelectionKey = null;
  activePickedPath = null;
  activeBlobUrl = "";
  inFlightLoads.clear();
  failedPaths.clear();
  evictAllBlobs();
  emit();
}

export function __getBlackRedRowArtCacheSizeForTest(): number {
  return blobCache.size;
}
