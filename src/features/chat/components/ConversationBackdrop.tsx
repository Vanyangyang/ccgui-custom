import { memo, useEffect, useMemo, useRef, useState } from "react";
import {
  corridorAttenuation,
  effectiveBackdropPreset,
  ensureBackdropImageLoaded,
  isProceduralBackdropPreset,
  resolveBackdropRgb,
  subscribeBackdropRouteChange,
  useBackdropSnapshot,
  type ChatBackdropPreset,
  type RgbTriplet,
} from "@/features/settings/backdrop";
import { cx } from "@/utils/cx";

const FRAME_STEP_MS = 32; // ~30fps ceiling to keep typing and streaming headroom ample.
const STREAMING_FRAME_STEP_MS = 160; // ~6fps while active chat streaming is running.
const STATIC_PHASE = 1.35;
const PARALLAX_FACTOR = 0.085;

const IS_LITTLE_ENDIAN = (() => {
  const buf = new ArrayBuffer(4);
  new DataView(buf).setUint32(0, 0x01020304, true);
  return new Uint8Array(buf)[0] === 4;
})();

function packRgba32([r, g, b]: RgbTriplet, alpha: number): number {
  const a = Math.round(clamp(alpha, 0, 1) * 255);
  return IS_LITTLE_ENDIAN
    ? ((a << 24) | (b << 16) | (g << 8) | r) >>> 0
    : ((r << 24) | (g << 16) | (b << 8) | a) >>> 0;
}

function backdropCanvasDpr(preset: ChatBackdropPreset, deviceDpr: number): number {
  if (preset === "bayer-wave" || preset === "aurora-silk" || preset === "komorebi") {
    return Math.min(1, deviceDpr);
  }
  if (preset === "matrix-rain") {
    return Math.min(1.5, deviceDpr);
  }
  return Math.min(1.25, deviceDpr);
}

function fillRadialBounds(
  ctx: CanvasRenderingContext2D,
  cx: number,
  cy: number,
  r: number,
  width: number,
  height: number,
): void {
  const x0 = Math.max(0, Math.floor(cx - r));
  const y0 = Math.max(0, Math.floor(cy - r));
  const x1 = Math.min(width, Math.ceil(cx + r));
  const y1 = Math.min(height, Math.ceil(cy + r));
  if (x1 > x0 && y1 > y0) {
    ctx.fillRect(x0, y0, x1 - x0, y1 - y0);
  }
}

interface BayerOffscreenBuffer {
  canvas: HTMLCanvasElement;
  ctx: CanvasRenderingContext2D;
  width: number;
  height: number;
  imageData: ImageData;
  pixels: Uint32Array;
}

const BAYER_4X4 = [
  [0, 8, 2, 10],
  [12, 4, 14, 6],
  [3, 11, 1, 9],
  [15, 7, 13, 5],
] as const;

const MATRIX_GLYPHS =
  "0123456789ABCDEF<>/{}[]#:=+*アイウエオカキクケコサシスセソタチツテト";

const CAN_DRAW_CANVAS = () =>
  typeof navigator === "undefined" ||
  !/jsdom/i.test(navigator.userAgent) ||
  Boolean(
    typeof HTMLCanvasElement !== "undefined" &&
      (HTMLCanvasElement.prototype.getContext as unknown as { mock?: unknown })?.mock,
  );

function clamp(v: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, v));
}

function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t;
}

function fract(x: number): number {
  return x - Math.floor(x);
}

function positiveMod(v: number, m: number): number {
  return ((v % m) + m) % m;
}

function rgba([r, g, b]: RgbTriplet, a: number): string {
  return `rgba(${r},${g},${b},${clamp(a, 0, 1).toFixed(3)})`;
}

function mixRgb(c1: RgbTriplet, c2: RgbTriplet, t: number): RgbTriplet {
  const k = clamp(t, 0, 1);
  return [
    Math.round(lerp(c1[0], c2[0], k)),
    Math.round(lerp(c1[1], c2[1], k)),
    Math.round(lerp(c1[2], c2[2], k)),
  ];
}

function mixRgba(c1: RgbTriplet, c2: RgbTriplet, t: number, a: number): string {
  return rgba(mixRgb(c1, c2, t), a);
}

function liftHighlight(c: RgbTriplet, isDark: boolean): RgbTriplet {
  const target: RgbTriplet = isDark ? [255, 255, 255] : [18, 24, 38];
  return mixRgb(c, target, isDark ? 0.42 : 0.16);
}

function isTimelineScrollTarget(target: EventTarget | null): target is HTMLElement {
  if (!(target instanceof HTMLElement)) return false;
  return (
    target.hasAttribute("data-backdrop-scroll-source") ||
    Boolean(target.firstElementChild?.hasAttribute("data-sentinel"))
  );
}

function findTimelineScroller(scope: HTMLElement | null): HTMLElement | null {
  if (!scope) return null;
  return (
    scope.querySelector<HTMLElement>("[data-backdrop-scroll-source]") ??
    scope.querySelector<HTMLElement>("[data-sentinel]")?.parentElement ??
    null
  );
}

interface DrawParams {
  width: number;
  height: number;
  phase: number;
  scrollY: number;
  baseAlpha: number;
  scaleNorm: number;
  scrim: number;
  preview: boolean;
  isDark: boolean;
  primary: RgbTriplet;
  secondary: RgbTriplet;
  tertiary: RgbTriplet;
}

interface RectBucket {
  fillStyle: string;
  rects: number[];
}

function flushRectBuckets(ctx: CanvasRenderingContext2D, buckets: RectBucket[]): void {
  for (let i = 0; i < buckets.length; i += 1) {
    const rects = buckets[i].rects;
    if (rects.length === 0) continue;
    ctx.fillStyle = buckets[i].fillStyle;
    ctx.beginPath();
    for (let j = 0; j < rects.length; j += 4) {
      ctx.rect(rects[j], rects[j + 1], rects[j + 2], rects[j + 3]);
    }
    ctx.fill();
  }
}

/** Tri-tone horizontal corridor gradient so flowing lines & horizon beams
 *  shift cleanly across primary -> secondary -> tertiary while softening behind text. */
function makeTriCorridorGradient(
  ctx: CanvasRenderingContext2D,
  params: DrawParams,
  cStart: RgbTriplet,
  cMid: RgbTriplet,
  cEnd: RgbTriplet,
  alphaScale: number,
): CanvasGradient {
  const grad = ctx.createLinearGradient(0, 0, params.width, 0);
  const stops = 12;
  for (let i = 0; i <= stops; i += 1) {
    const t = i / stops;
    const x = t * params.width;
    const att = corridorAttenuation(x, params.width, params.scrim, params.preview);
    const rgb = t < 0.5 ? mixRgb(cStart, cMid, t * 2) : mixRgb(cMid, cEnd, (t - 0.5) * 2);
    grad.addColorStop(t, rgba(rgb, params.baseAlpha * alphaScale * att));
  }
  return grad;
}

/**
 * 1. Aurora Silk — Liquid multi-tone aurora clouds + luminous silk ribbon currents.
 */
function drawAuroraSilk(ctx: CanvasRenderingContext2D, params: DrawParams): void {
  const {
    width,
    height,
    phase,
    scrollY,
    baseAlpha,
    scaleNorm,
    scrim,
    preview,
    isDark,
    primary,
    secondary,
    tertiary,
  } = params;

  // Layer 1: Liquid tri-tone aurora clouds
  const radiusBase = Math.max(width, height) * lerp(0.36, 0.56, scaleNorm);
  const orbs: {
    bx: number;
    by: number;
    ax: number;
    ay: number;
    fx: number;
    fy: number;
    rScale: number;
    rgb: RgbTriplet;
  }[] = [
    { bx: 0.12, by: 0.22, ax: 0.09, ay: 0.1, fx: 0.42, fy: 0.34, rScale: 1.08, rgb: primary },
    { bx: 0.88, by: 0.24, ax: 0.08, ay: 0.11, fx: 0.36, fy: 0.48, rScale: 1.02, rgb: secondary },
    { bx: 0.5, by: 0.18, ax: 0.14, ay: 0.08, fx: 0.29, fy: 0.41, rScale: 0.88, rgb: tertiary },
    { bx: 0.16, by: 0.8, ax: 0.08, ay: 0.09, fx: 0.47, fy: 0.31, rScale: 0.96, rgb: tertiary },
    { bx: 0.84, by: 0.78, ax: 0.09, ay: 0.08, fx: 0.39, fy: 0.45, rScale: 1.06, rgb: primary },
  ];

  const cloudGain = isDark ? 0.52 : 0.44;
  for (let i = 0; i < orbs.length; i += 1) {
    const o = orbs[i];
    const scrollShift = Math.sin(scrollY * 0.003 + i * 1.6) * 0.055;
    const cx = (o.bx + Math.sin(phase * o.fx + i * 1.45) * o.ax) * width;
    const cy = (o.by + scrollShift + Math.cos(phase * o.fy + i * 2.05) * o.ay) * height;
    const r = Math.max(32, radiusBase * o.rScale);
    const att = corridorAttenuation(cx, width, scrim, preview);
    const peakAlpha = baseAlpha * cloudGain * (0.28 + 0.72 * att);
    if (peakAlpha < 0.01) continue;

    const grad = ctx.createRadialGradient(cx, cy, 0, cx, cy, r);
    grad.addColorStop(0, rgba(o.rgb, peakAlpha));
    grad.addColorStop(0.45, rgba(o.rgb, peakAlpha * 0.46));
    grad.addColorStop(0.8, rgba(o.rgb, peakAlpha * 0.12));
    grad.addColorStop(1, rgba(o.rgb, 0));
    ctx.fillStyle = grad;
    fillRadialBounds(ctx, cx, cy, r, width, height);
  }

  // Layer 2: Flowing silk ribbon currents weaving across the canvas
  const ribbonCount = Math.round(lerp(13, 23, scaleNorm) * (preview ? 0.72 : 1));
  const segments = preview ? 26 : 46;
  const strokes = [
    {
      stroke: makeTriCorridorGradient(ctx, params, primary, secondary, tertiary, 0.28),
      lineWidth: 0.95,
    },
    {
      stroke: makeTriCorridorGradient(ctx, params, secondary, tertiary, primary, 0.48),
      lineWidth: 1.25,
    },
    {
      stroke: makeTriCorridorGradient(ctx, params, tertiary, primary, secondary, 0.72),
      lineWidth: 1.6,
    },
  ];
  const scrollDrift = Math.sin(scrollY * 0.004) * 0.07;

  for (let tier = 0; tier < strokes.length; tier += 1) {
    ctx.strokeStyle = strokes[tier].stroke;
    ctx.lineWidth = strokes[tier].lineWidth;
    ctx.beginPath();

    for (let i = 0; i < ribbonCount; i += 1) {
      const u = ribbonCount > 1 ? (i / (ribbonCount - 1)) * 2 - 1 : 0;
      const absU = Math.abs(u);
      const ribbonTier = absU <= 0.26 ? 2 : absU <= 0.64 ? 1 : 0;
      if (ribbonTier !== tier) continue;

      for (let s = 0; s <= segments; s += 1) {
        const t = s / segments;
        const x = t * width;
        const spine =
          height *
          (0.52 +
            scrollDrift +
            0.14 * Math.sin(t * 4.0 - phase * 0.85 + scrollY * 0.002) +
            0.08 * Math.cos(t * 2.4 + phase * 0.55));
        const pinch =
          0.26 +
          0.74 * Math.pow(0.5 + 0.5 * Math.sin(t * 3.2 + phase * 0.9 + i * 0.15), 1.35);
        const fold =
          Math.sin(t * 5.8 + i * 0.42 - phase * 1.05) * (preview ? 10 : 22) * (1 - absU * 0.3);
        const y = spine + u * height * 0.44 * pinch + fold;
        if (s === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
    }
    ctx.stroke();
  }
}

function acquireBayerOffscreen(
  ref: { current: BayerOffscreenBuffer | null } | undefined,
  offW: number,
  offH: number,
): BayerOffscreenBuffer | null {
  if (!ref || typeof document === "undefined") return null;
  const existing = ref.current;
  if (existing && existing.width === offW && existing.height === offH) {
    return existing;
  }
  const canvas = existing?.canvas ?? document.createElement("canvas");
  canvas.width = offW;
  canvas.height = offH;
  const offCtx = canvas.getContext("2d");
  if (
    !offCtx ||
    typeof offCtx.createImageData !== "function" ||
    typeof offCtx.putImageData !== "function"
  ) {
    return null;
  }
  const imageData = offCtx.createImageData(offW, offH);
  if (!imageData?.data?.buffer) {
    return null;
  }
  const next: BayerOffscreenBuffer = {
    canvas,
    ctx: offCtx,
    width: offW,
    height: offH,
    imageData,
    pixels: new Uint32Array(imageData.data.buffer),
  };
  ref.current = next;
  return next;
}

/**
 * 2. Bayer Wave — Expressive halftone dither ocean with tri-tone wave crests.
 * Draws onto a compact 3x3-px-per-cell offscreen bitmap and scales up in a
 * single nearest-neighbor `drawImage` pass instead of issuing thousands of
 * canvas `rect` path segments per frame.
 */
function drawBayerWave(
  ctx: CanvasRenderingContext2D,
  params: DrawParams,
  offscreenRef?: { current: BayerOffscreenBuffer | null },
): void {
  const {
    width,
    height,
    phase,
    scrollY,
    baseAlpha,
    scaleNorm,
    scrim,
    preview,
    primary,
    secondary,
    tertiary,
  } = params;

  const step = Math.round(lerp(16, 8, scaleNorm) * (preview ? 0.82 : 1));
  const halfW = width * 0.5;
  const halfH = height * 0.5;
  const firstRow = Math.floor(scrollY / step);
  const cols = Math.max(1, Math.ceil(width / step) + 1);
  const rows = Math.max(1, Math.ceil(height / step) + 2);
  const offsetY = firstRow * step - scrollY;
  const phase1 = phase * 1.25;
  const phase2 = phase * 0.85;
  const phase3 = phase * 1.05;

  const offW = cols * 3;
  const offH = rows * 3;
  const offscreen =
    typeof ctx.drawImage === "function"
      ? acquireBayerOffscreen(offscreenRef, offW, offH)
      : null;

  if (offscreen) {
    const { pixels } = offscreen;
    pixels.fill(0);
    const palette32 = [
      packRgba32(primary, baseAlpha * 0.24),
      packRgba32(mixRgb(primary, secondary, 0.35), baseAlpha * 0.46),
      packRgba32(mixRgb(primary, secondary, 0.78), baseAlpha * 0.7),
      packRgba32(mixRgb(secondary, tertiary, 0.55), baseAlpha * 0.92),
      packRgba32(tertiary, Math.min(0.95, baseAlpha * 1.15)),
    ];

    for (let col = 0; col < cols; col += 1) {
      const gx = (col + 0.5) * step;
      if (gx >= width + step) break;
      const att = corridorAttenuation(gx, width, scrim, preview);
      if (att <= 0.02) continue;
      const bCol = col & 3;
      const corridorBoost = 0.22 + 0.78 * att;
      const strengthAtt = 0.34 + 0.66 * att;
      const dx = gx - halfW;
      const dx2 = dx * dx;
      const xP1 = gx * 0.008 - phase1;
      const xP2 = gx * 0.0052 + phase2;
      const baseX = col * 3;

      for (let rIdx = 0; rIdx < rows; rIdx += 1) {
        const row = firstRow + rIdx;
        const gy = (rIdx + 0.5) * step + offsetY;
        if (gy >= height + step) break;
        if (gy + step < 0) continue;

        const wy = (row + 0.5) * step;
        const dy = gy - halfH;
        const w1 = Math.sin(xP1 - wy * 0.006);
        const w2 = Math.cos(xP2 + wy * 0.009);
        const w3 = Math.cos(Math.sqrt(dx2 + dy * dy) * 0.011 - phase3);
        const raw = clamp((w1 * 0.46 + w2 * 0.32 + w3 * 0.22 + 1) * 0.5, 0, 1);
        const density = clamp(raw * (0.95 + 0.05 * raw) * corridorBoost, 0, 1);

        const threshold = (BAYER_4X4[row & 3][bCol] + 0.5) / 16;
        if (density <= threshold) continue;

        const strength = clamp((density - threshold) * 1.85, 0, 1) * strengthAtt;
        const bIdx = Math.min(4, Math.floor(strength * 5));
        const color = palette32[bIdx];
        const row0 = rIdx * 3 * offW + baseX;
        const row1 = row0 + offW;
        if (bIdx === 4) {
          const row2 = row1 + offW;
          pixels[row0] = color;
          pixels[row0 + 1] = color;
          pixels[row0 + 2] = color;
          pixels[row1] = color;
          pixels[row1 + 1] = color;
          pixels[row1 + 2] = color;
          pixels[row2] = color;
          pixels[row2 + 1] = color;
          pixels[row2 + 2] = color;
        } else {
          pixels[row0] = color;
          pixels[row0 + 1] = color;
          pixels[row1] = color;
          pixels[row1 + 1] = color;
        }
      }
    }

    offscreen.ctx.putImageData(offscreen.imageData, 0, 0);
    const prevSmoothing = ctx.imageSmoothingEnabled;
    ctx.imageSmoothingEnabled = false;
    ctx.drawImage(offscreen.canvas, 0, 0, offW, offH, 0, offsetY, cols * step, rows * step);
    ctx.imageSmoothingEnabled = prevSmoothing;
    return;
  }

  // Fallback for minimal mock 2D contexts without ImageData/drawImage.
  const dot = Math.max(2.5, Math.round(step * 0.62));
  const peakDot = dot + 1.2;
  const halfDot = dot * 0.5;
  const halfPeak = peakDot * 0.5;

  const buckets: RectBucket[] = [
    { fillStyle: rgba(primary, baseAlpha * 0.24), rects: [] },
    { fillStyle: mixRgba(primary, secondary, 0.35, baseAlpha * 0.46), rects: [] },
    { fillStyle: mixRgba(primary, secondary, 0.78, baseAlpha * 0.7), rects: [] },
    { fillStyle: mixRgba(secondary, tertiary, 0.55, baseAlpha * 0.92), rects: [] },
    { fillStyle: rgba(tertiary, Math.min(0.95, baseAlpha * 1.15)), rects: [] },
  ];

  for (let col = 0, gx = step * 0.5; gx < width; col += 1, gx += step) {
    const att = corridorAttenuation(gx, width, scrim, preview);
    if (att <= 0.02) continue;
    const bCol = col & 3;
    const corridorBoost = 0.22 + 0.78 * att;
    const strengthAtt = 0.34 + 0.66 * att;
    const px = Math.round(gx - halfDot);
    const dx = gx - halfW;
    const dx2 = dx * dx;
    const xP1 = gx * 0.008 - phase1;
    const xP2 = gx * 0.0052 + phase2;

    for (let row = firstRow; ; row += 1) {
      const gy = (row + 0.5) * step - scrollY;
      if (gy >= height + step) break;
      const py = Math.round(gy - halfDot);
      if (py + peakDot < 0 || py > height) continue;

      const wy = (row + 0.5) * step;
      const dy = gy - halfH;
      const w1 = Math.sin(xP1 - wy * 0.006);
      const w2 = Math.cos(xP2 + wy * 0.009);
      const w3 = Math.cos(Math.sqrt(dx2 + dy * dy) * 0.011 - phase3);
      const raw = clamp((w1 * 0.46 + w2 * 0.32 + w3 * 0.22 + 1) * 0.5, 0, 1);
      const density = clamp(raw * (0.95 + 0.05 * raw) * corridorBoost, 0, 1);

      const threshold = (BAYER_4X4[row & 3][bCol] + 0.5) / 16;
      if (density <= threshold) continue;

      const strength = clamp((density - threshold) * 1.85, 0, 1) * strengthAtt;
      const bIdx = Math.min(4, Math.floor(strength * 5));
      if (bIdx === 4) {
        buckets[4].rects.push(
          Math.round(gx - halfPeak),
          Math.round(gy - halfPeak),
          peakDot,
          peakDot,
        );
      } else {
        buckets[bIdx].rects.push(px, py, dot, dot);
      }
    }
  }

  flushRectBuckets(ctx, buckets);
}

/**
 * 3. Synth Horizon — 3D perspective retro-cyber grid, neon horizon glow & sliced sun.
 */
function drawSynthHorizon(ctx: CanvasRenderingContext2D, params: DrawParams): void {
  const {
    width,
    height,
    phase,
    scrollY,
    baseAlpha,
    scaleNorm,
    scrim,
    preview,
    isDark,
    primary,
    secondary,
    tertiary,
  } = params;

  const horizonY = height * (preview ? 0.44 : 0.48) + Math.sin(scrollY * 0.0025) * (preview ? 4 : 12);
  const vanishX = width * 0.5;

  // Upper sky stars
  const starCount = preview ? 18 : 38;
  for (let i = 0; i < starCount; i += 1) {
    const sx = fract(0.61803398875 * (i + 1) + 0.11) * width;
    const sy = fract(0.38196601125 * (i + 1) + 0.07) * (horizonY * 0.9);
    const att = corridorAttenuation(sx, width, scrim, preview);
    const twinkle = 0.45 + 0.55 * Math.sin(phase * (0.8 + fract(i * 0.37) * 1.1) + i * 2.1);
    const alpha = baseAlpha * 0.75 * twinkle * att;
    if (alpha < 0.02) continue;
    const size = i % 5 === 0 ? 2.4 : 1.5;
    ctx.fillStyle = rgba(i % 2 === 0 ? tertiary : secondary, alpha);
    ctx.fillRect(sx - size * 0.5, sy - size * 0.5, size, size);
  }

  // Retro sliced sun / orbital disc above horizon (softened by center corridor)
  const sunR = Math.min(width * 0.14, horizonY * 0.72);
  const sunCy = horizonY - sunR * 0.22;
  const sunAtt = Math.max(0.24, corridorAttenuation(vanishX, width, scrim, preview));
  if (sunR > 10) {
    const halo = ctx.createRadialGradient(vanishX, horizonY, sunR * 0.2, vanishX, horizonY, sunR * 2.4);
    halo.addColorStop(0, rgba(secondary, baseAlpha * (isDark ? 0.44 : 0.34) * sunAtt));
    halo.addColorStop(0.45, rgba(primary, baseAlpha * 0.18 * sunAtt));
    halo.addColorStop(1, rgba(primary, 0));
    ctx.fillStyle = halo;
    ctx.fillRect(vanishX - sunR * 2.4, Math.max(0, horizonY - sunR * 2.4), sunR * 4.8, sunR * 3.2);

    ctx.save();
    ctx.beginPath();
    ctx.arc(vanishX, sunCy, sunR, Math.PI, Math.PI * 2);
    ctx.lineTo(vanishX + sunR, horizonY);
    ctx.lineTo(vanishX - sunR, horizonY);
    ctx.closePath();
    const sunGrad = ctx.createLinearGradient(vanishX, sunCy - sunR, vanishX, horizonY);
    sunGrad.addColorStop(0, rgba(tertiary, baseAlpha * 0.62 * sunAtt));
    sunGrad.addColorStop(0.55, rgba(secondary, baseAlpha * 0.52 * sunAtt));
    sunGrad.addColorStop(1, rgba(primary, baseAlpha * 0.28 * sunAtt));
    ctx.fillStyle = sunGrad;
    ctx.fill();
    ctx.restore();
  }

  // Glowing horizon energy band
  const bandH = preview ? 16 : 36;
  const bandGrad = ctx.createLinearGradient(0, horizonY - bandH, 0, horizonY + bandH);
  bandGrad.addColorStop(0, rgba(primary, 0));
  bandGrad.addColorStop(0.5, rgba(secondary, baseAlpha * (isDark ? 0.42 : 0.34)));
  bandGrad.addColorStop(1, rgba(primary, 0));
  ctx.fillStyle = bandGrad;
  ctx.fillRect(0, horizonY - bandH, width, bandH * 2);

  // Horizon main laser line
  ctx.strokeStyle = makeTriCorridorGradient(ctx, params, primary, secondary, tertiary, 0.92);
  ctx.lineWidth = preview ? 1.3 : 1.8;
  ctx.beginPath();
  ctx.moveTo(0, horizonY);
  ctx.lineTo(width, horizonY);
  ctx.stroke();

  // Perspective radial meridians extending from vanishing point to floor bottom
  const floorH = Math.max(1, height - horizonY);
  const rayHalfCount = Math.round(lerp(8, 16, scaleNorm) * (preview ? 0.78 : 1));
  const spread = width * 2.4;

  for (let i = -rayHalfCount; i <= rayHalfCount; i += 1) {
    const u = i / Math.max(1, rayHalfCount);
    const botX = vanishX + u * spread * 0.55;
    const topX = vanishX + u * width * 0.08;
    const midAtt = corridorAttenuation(lerp(topX, botX, 0.55), width, scrim, preview);
    const edgeBoost = 0.35 + 0.65 * Math.min(1, Math.abs(u) * 1.15);
    const alpha = baseAlpha * 0.74 * midAtt * edgeBoost;
    if (alpha < 0.015) continue;

    const rayGrad = ctx.createLinearGradient(topX, horizonY, botX, height);
    rayGrad.addColorStop(0, rgba(primary, alpha * 0.35));
    rayGrad.addColorStop(0.55, rgba(secondary, alpha * 0.85));
    rayGrad.addColorStop(1, rgba(tertiary, alpha));
    ctx.strokeStyle = rayGrad;
    ctx.lineWidth = Math.abs(u) > 0.55 ? 1.25 : 1.0;
    ctx.beginPath();
    ctx.moveTo(topX, horizonY);
    ctx.lineTo(botX, height);
    ctx.stroke();
  }

  // Scrolling horizontal perspective grid lines rushing toward the viewer
  const hLines = Math.round(lerp(9, 17, scaleNorm) * (preview ? 0.75 : 1));
  const travel = positiveMod(phase * 0.24 + scrollY * 0.0022, 1);

  for (let i = 0; i < hLines; i += 1) {
    const t = fract((i + travel) / hLines);
    const depth = Math.pow(t, 2.25);
    const y = horizonY + depth * floorH;
    if (y > height + 2) continue;

    const alphaScale = (0.2 + 0.82 * depth) * (0.4 + 0.6 * Math.min(1, t * 2.2));
    ctx.strokeStyle = makeTriCorridorGradient(ctx, params, primary, secondary, tertiary, alphaScale);
    ctx.lineWidth = lerp(0.8, preview ? 1.5 : 2.0, depth);
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(width, y);
    ctx.stroke();
  }
}

/**
 * 4. Komorebi — Volumetric sunlit rays, layered bokeh orbs & floating dust motes.
 */
function drawKomorebi(ctx: CanvasRenderingContext2D, params: DrawParams): void {
  const {
    width,
    height,
    phase,
    scrollY,
    baseAlpha,
    scaleNorm,
    scrim,
    preview,
    isDark,
    primary,
    secondary,
    tertiary,
  } = params;

  // Ambient sunlight canopy wash from upper-left & upper-right
  const washR = Math.max(width, height) * 0.68;
  const washGrad = ctx.createRadialGradient(width * 0.14, 0, 0, width * 0.14, 0, washR);
  washGrad.addColorStop(0, rgba(primary, baseAlpha * (isDark ? 0.34 : 0.28)));
  washGrad.addColorStop(0.55, rgba(tertiary, baseAlpha * 0.12));
  washGrad.addColorStop(1, rgba(primary, 0));
  ctx.fillStyle = washGrad;
  fillRadialBounds(ctx, width * 0.14, 0, washR, width, height);

  // Volumetric slanted Tyndall sunbeams
  const beamPositions = [0.04, 0.16, 0.3, 0.48, 0.66, 0.82, 0.94];
  const beamGain = baseAlpha * (isDark ? 0.46 : 0.4);

  for (let i = 0; i < beamPositions.length; i += 1) {
    const bp = beamPositions[i];
    const sway = Math.sin(phase * 0.34 + i * 1.15) * 0.028;
    const xTop = (bp + sway) * width + Math.sin(scrollY * 0.002 + i) * (preview ? 6 : 16);
    const slant = width * 0.16 + Math.cos(phase * 0.26 + i * 0.9) * (preview ? 8 : 20);
    const wTop = lerp(52, 108, scaleNorm) * (preview ? 0.46 : 1) * (0.76 + (i % 3) * 0.24);
    const wBot = wTop * 1.72;
    const att = corridorAttenuation(xTop + slant * 0.42, width, scrim, preview);
    const breath = 0.72 + 0.28 * Math.sin(phase * 0.45 + i * 1.7);
    const peak = beamGain * att * breath;
    if (peak < 0.008) continue;

    const rgb = i % 3 === 0 ? primary : i % 3 === 1 ? tertiary : secondary;
    const grad = ctx.createLinearGradient(xTop, 0, xTop + slant, height);
    grad.addColorStop(0, rgba(rgb, peak * 0.35));
    grad.addColorStop(0.28, rgba(rgb, peak));
    grad.addColorStop(0.74, rgba(rgb, peak * 0.56));
    grad.addColorStop(1, rgba(rgb, 0));

    ctx.fillStyle = grad;
    ctx.beginPath();
    ctx.moveTo(xTop - wTop * 0.5, 0);
    ctx.lineTo(xTop + wTop * 0.5, 0);
    ctx.lineTo(xTop + slant + wBot * 0.5, height);
    ctx.lineTo(xTop + slant - wBot * 0.5, height);
    ctx.closePath();
    ctx.fill();
  }

  // Soft-focus bokeh orbs & luminous lens rings
  const bokehCount = Math.round(lerp(14, 24, scaleNorm) * (preview ? 0.65 : 1));
  const bokehGain = baseAlpha * (isDark ? 0.58 : 0.48);
  const edgeSpan = preview ? 16 : 44;

  for (let i = 0; i < bokehCount; i += 1) {
    const hx = fract(0.61803398875 * (i + 1) + 0.09);
    const hy = fract(0.38196601125 * (i + 1) + 0.31);
    const cx = hx * width + Math.sin(phase * 0.34 + i * 1.7) * (preview ? 10 : 28);
    const cy = positiveMod(
      hy * height - scrollY * 0.85 - phase * (preview ? 4 : 8) * (0.4 + fract(i * 0.47)) +
        Math.cos(phase * 0.28 + i * 1.3) * (preview ? 6 : 16),
      height,
    );
    const edgeFade = clamp(Math.min(cy, height - cy) / edgeSpan, 0, 1);
    const att = corridorAttenuation(cx, width, scrim, preview);
    const spotAlpha = bokehGain * att * edgeFade;
    if (spotAlpha < 0.01) continue;

    const r = Math.max(
      12,
      lerp(32, 76, scaleNorm) * (preview ? 0.42 : 1) * (0.62 + 0.62 * fract(i * 0.71)),
    );
    const rgb = i % 3 === 0 ? primary : i % 3 === 1 ? tertiary : secondary;
    const isRing = i % 3 === 2;

    const grad = ctx.createRadialGradient(cx, cy, 0, cx, cy, r);
    if (isRing) {
      grad.addColorStop(0, rgba(rgb, spotAlpha * 0.14));
      grad.addColorStop(0.74, rgba(rgb, spotAlpha * 0.24));
      grad.addColorStop(0.92, rgba(rgb, spotAlpha * 0.56));
      grad.addColorStop(1, rgba(rgb, 0));
    } else {
      grad.addColorStop(0, rgba(rgb, spotAlpha));
      grad.addColorStop(0.55, rgba(rgb, spotAlpha * 0.42));
      grad.addColorStop(1, rgba(rgb, 0));
    }
    ctx.fillStyle = grad;
    ctx.fillRect(cx - r, cy - r, r * 2, r * 2);
  }
}

/**
 * 5. Matrix Rain — Cascading terminal glyph streams with glowing heads.
 */
function drawMatrixRain(ctx: CanvasRenderingContext2D, params: DrawParams): void {
  const {
    width,
    height,
    phase,
    scrollY,
    baseAlpha,
    scaleNorm,
    scrim,
    preview,
    isDark,
    primary,
    secondary,
    tertiary,
  } = params;

  const colStep = Math.round(lerp(28, 16, scaleNorm) * (preview ? 0.84 : 1));
  const rowStep = Math.max(11, Math.round(colStep * 0.96));
  const fontSize = Math.max(10, Math.round(colStep * 0.68));
  const totalRows = Math.ceil(height / rowStep) + 18;
  const hasFillText = typeof ctx.fillText === "function";

  if (hasFillText) {
    ctx.font = `600 ${fontSize}px ui-monospace, SFMono-Regular, Menlo, Consolas, monospace`;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
  }

  const headRgb = liftHighlight(tertiary, isDark);

  for (let col = 0, x = colStep * 0.5; x < width; col += 1, x += colStep) {
    const att = corridorAttenuation(x, width, scrim, preview);
    if (att <= 0.03) continue;

    const h1 = fract(Math.sin(col * 12.9898 + 1.23) * 43758.5453);
    const h2 = fract(Math.cos(col * 78.233 + 4.56) * 24634.6345);
    const colSpeed = 1.6 + h1 * 2.2;
    const trailLen = Math.round(lerp(7, 15, h2) * (preview ? 0.72 : 1));
    const headRowFloat = positiveMod(
      phase * colSpeed * 1.9 + scrollY * 0.05 + h2 * totalRows,
      totalRows,
    );
    const headRow = Math.floor(headRowFloat);

    for (let k = 0; k < trailLen; k += 1) {
      const r = headRow - k;
      const y = (r + 0.5) * rowStep;
      if (y < -rowStep || y > height + rowStep) continue;

      const fade = Math.pow(1 - k / trailLen, 1.45);
      const alpha = baseAlpha * (k === 0 ? 1.2 : k <= 2 ? 0.95 : 0.85) * fade * att;
      if (alpha < 0.025) continue;

      const color =
        k === 0
          ? rgba(headRgb, Math.min(0.98, alpha))
          : k <= 2
            ? rgba(secondary, alpha)
            : mixRgba(primary, secondary, fade * 0.45, alpha);

      if (k === 0) {
        ctx.fillStyle = rgba(tertiary, alpha * 0.24);
        ctx.fillRect(x - fontSize * 0.52, y - fontSize * 0.52, fontSize * 1.04, fontSize * 1.04);
      }

      if (hasFillText) {
        const glyphTick = Math.floor(phase * 2.4 + col * 3 + r * 5);
        const glyphIdx = positiveMod(col * 17 + r * 31 + glyphTick, MATRIX_GLYPHS.length);
        ctx.fillStyle = color;
        ctx.fillText(MATRIX_GLYPHS[glyphIdx], x, y);
      } else {
        ctx.fillStyle = color;
        ctx.fillRect(x - fontSize * 0.3, y - fontSize * 0.3, fontSize * 0.6, fontSize * 0.6);
      }
    }
  }
}

/**
 * 6. Starfield Nebula — Deep-space tri-tone dust bands, 3-depth parallax stars & meteors.
 */
function drawStarfieldNebula(ctx: CanvasRenderingContext2D, params: DrawParams): void {
  const {
    width,
    height,
    phase,
    scrollY,
    baseAlpha,
    scaleNorm,
    scrim,
    preview,
    isDark,
    primary,
    secondary,
    tertiary,
  } = params;

  // Layer 1: Diagonal tri-tone nebula clouds
  const nebulaBands: { x: number; y: number; r: number; rgb: RgbTriplet }[] = [
    { x: 0.14, y: 0.78, r: 0.44, rgb: primary },
    { x: 0.34, y: 0.52, r: 0.36, rgb: secondary },
    { x: 0.68, y: 0.44, r: 0.4, rgb: tertiary },
    { x: 0.86, y: 0.22, r: 0.46, rgb: primary },
    { x: 0.82, y: 0.76, r: 0.34, rgb: secondary },
  ];
  const baseDim = Math.max(width, height);
  const nebulaGain = baseAlpha * (isDark ? 0.38 : 0.3);

  for (let i = 0; i < nebulaBands.length; i += 1) {
    const b = nebulaBands[i];
    const cx = (b.x + Math.sin(phase * 0.18 + i * 1.5) * 0.04) * width;
    const cy = positiveMod(
      (b.y + Math.cos(phase * 0.15 + i * 1.9) * 0.04) * height - scrollY * 0.18,
      height * 1.2,
    ) - height * 0.1;
    const r = Math.max(30, baseDim * b.r * lerp(0.85, 1.15, scaleNorm));
    const att = corridorAttenuation(cx, width, scrim, preview);
    const peak = nebulaGain * (0.25 + 0.75 * att);
    if (peak < 0.008) continue;

    const grad = ctx.createRadialGradient(cx, cy, 0, cx, cy, r);
    grad.addColorStop(0, rgba(b.rgb, peak));
    grad.addColorStop(0.5, rgba(b.rgb, peak * 0.36));
    grad.addColorStop(1, rgba(b.rgb, 0));
    ctx.fillStyle = grad;
    fillRadialBounds(ctx, cx, cy, r, width, height);
  }

  // Layer 2: 3-depth parallax starfield + 4-point star sparkles
  const totalStars = Math.round(lerp(56, 130, scaleNorm) * (preview ? 0.52 : 1));
  const brightRgb = liftHighlight(tertiary, isDark);

  for (let i = 0; i < totalStars; i += 1) {
    const layer = i % 10 === 0 ? 2 : i % 3 === 0 ? 1 : 0; // 0=far, 1=mid, 2=near bright
    const depthSpeed = layer === 2 ? 1.45 : layer === 1 ? 0.82 : 0.35;
    const hx = fract(0.61803398875 * (i + 1) + 0.17);
    const hy = fract(0.38196601125 * (i + 1) + 0.23);
    const driftX = Math.sin(phase * 0.12 * depthSpeed + i) * (preview ? 3 : 7);
    const sx = positiveMod(hx * width + driftX, width);
    const sy = positiveMod(hy * height - scrollY * depthSpeed, height);
    const att = corridorAttenuation(sx, width, scrim, preview);
    if (att <= 0.02) continue;

    const twinkleFreq = 0.7 + fract(i * 0.43) * 1.4;
    const twinkle = 0.52 + 0.48 * Math.sin(phase * twinkleFreq + i * 1.9);
    const rgb = layer === 2 ? brightRgb : layer === 1 ? (i % 2 === 0 ? secondary : tertiary) : primary;
    const alpha = baseAlpha * (layer === 2 ? 1.2 : layer === 1 ? 0.92 : 0.65) * twinkle * att;
    if (alpha < 0.02) continue;

    const radius =
      (layer === 2 ? 2.1 : layer === 1 ? 1.45 : 0.95) *
      lerp(0.85, 1.25, scaleNorm) *
      (preview ? 0.85 : 1);

    ctx.fillStyle = rgba(rgb, Math.min(0.98, alpha));
    ctx.beginPath();
    ctx.arc(sx, sy, radius, 0, Math.PI * 2);
    ctx.fill();

    // 4-point diffraction spikes + halo for hero foreground stars
    if (layer === 2 && att > 0.35) {
      const arm = radius * 4.2 * (0.75 + 0.25 * twinkle);
      ctx.strokeStyle = rgba(rgb, alpha * 0.65);
      ctx.lineWidth = 0.9;
      ctx.beginPath();
      ctx.moveTo(sx - arm, sy);
      ctx.lineTo(sx + arm, sy);
      ctx.moveTo(sx, sy - arm);
      ctx.lineTo(sx, sy + arm);
      ctx.stroke();

      const glow = ctx.createRadialGradient(sx, sy, 0, sx, sy, arm * 1.15);
      glow.addColorStop(0, rgba(rgb, alpha * 0.35));
      glow.addColorStop(1, rgba(rgb, 0));
      ctx.fillStyle = glow;
      ctx.fillRect(sx - arm * 1.15, sy - arm * 1.15, arm * 2.3, arm * 2.3);
    }
  }

  // Layer 3: Periodic luminous meteors gliding across side wings
  const meteorCount = preview ? 2 : 3;
  for (let m = 0; m < meteorCount; m += 1) {
    const cycle = positiveMod(phase * 0.22 + m * 0.37, 1);
    const activeWindow = 0.34;
    if (cycle > activeWindow) continue;
    const prog = cycle / activeWindow;
    const envelope = Math.sin(prog * Math.PI);
    const fromRight = m % 2 === 0;
    const startX = fromRight ? width * (0.94 - m * 0.06) : width * (0.06 + m * 0.08);
    const startY = height * (0.1 + m * 0.2);
    const travelX = (fromRight ? -1 : 1) * width * (preview ? 0.26 : 0.22);
    const travelY = height * (preview ? 0.42 : 0.32);

    const headX = startX + travelX * prog;
    const headY = startY + travelY * prog;
    const tailX = headX - travelX * 0.32;
    const tailY = headY - travelY * 0.32;
    const att = corridorAttenuation(headX, width, scrim, preview);
    const mAlpha = baseAlpha * 1.1 * envelope * att;
    if (mAlpha < 0.02) continue;

    const trail = ctx.createLinearGradient(headX, headY, tailX, tailY);
    trail.addColorStop(0, rgba(brightRgb, Math.min(0.95, mAlpha)));
    trail.addColorStop(0.35, rgba(secondary, mAlpha * 0.65));
    trail.addColorStop(1, rgba(primary, 0));
    ctx.strokeStyle = trail;
    ctx.lineWidth = preview ? 1.5 : 2.0;
    ctx.beginPath();
    ctx.moveTo(headX, headY);
    ctx.lineTo(tailX, tailY);
    ctx.stroke();

    ctx.fillStyle = rgba(brightRgb, Math.min(0.98, mAlpha));
    ctx.beginPath();
    ctx.arc(headX, headY, preview ? 1.8 : 2.3, 0, Math.PI * 2);
    ctx.fill();
  }
}

function renderPreset(
  ctx: CanvasRenderingContext2D,
  preset: ChatBackdropPreset,
  params: DrawParams,
  bayerOffscreenRef?: { current: BayerOffscreenBuffer | null },
): void {
  if (preset === "aurora-silk") drawAuroraSilk(ctx, params);
  else if (preset === "bayer-wave") drawBayerWave(ctx, params, bayerOffscreenRef);
  else if (preset === "synth-horizon") drawSynthHorizon(ctx, params);
  else if (preset === "komorebi") drawKomorebi(ctx, params);
  else if (preset === "matrix-rain") drawMatrixRain(ctx, params);
  else if (preset === "starfield-nebula") drawStarfieldNebula(ctx, params);
}

/**
 * Ambient backdrop mounted behind the active conversation timeline/composer.
 * Isolates itself via CSS `-z-10` under an isolated parent column, throttles
 * to <= 30fps (and ~6fps during active streaming), keeps animation time across
 * visibility changes, supports zero-reflow passive scroll parallax,
 * and applies single-pass readability corridor protection without double-dimming
 * procedural canvases.
 */
export const ConversationBackdrop = memo(function ConversationBackdrop({
  preview = false,
  throttled = false,
  className,
}: {
  preview?: boolean;
  throttled?: boolean;
  className?: string;
}) {
  const { backdrop, themeRevision } = useBackdropSnapshot();
  const preset = effectiveBackdropPreset(backdrop);
  const rootRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const imageLayerRef = useRef<HTMLDivElement>(null);
  const bayerOffscreenRef = useRef<BayerOffscreenBuffer | null>(null);
  const throttledRef = useRef(throttled);
  throttledRef.current = throttled;
  const phaseRef = useRef(STATIC_PHASE);
  const scrollTopRef = useRef(0);
  const [customImageUrl, setCustomImageUrl] = useState("");

  const { isDark, primaryRgb, secondaryRgb, tertiaryRgb } = useMemo(() => {
    const dark =
      typeof document !== "undefined" &&
      document.documentElement.classList.contains("dark");
    const accent =
      typeof document !== "undefined" ? document.documentElement.dataset.accent : "blue";
    const { primary, secondary, tertiary } = resolveBackdropRgb(backdrop, accent, dark);
    return {
      isDark: dark,
      primaryRgb: primary,
      secondaryRgb: secondary,
      tertiaryRgb: tertiary,
    };
    // themeRevision refreshes accent/dark colors synchronously on Settings changes.
  }, [backdrop, themeRevision]);

  useEffect(() => {
    if (preset !== "custom-image" || !backdrop.imageFile || !CAN_DRAW_CANVAS()) {
      setCustomImageUrl("");
      return;
    }
    let alive = true;
    void ensureBackdropImageLoaded(backdrop.imageFile)
      .then((url) => {
        if (alive) setCustomImageUrl(url);
      })
      .catch(() => {
        if (alive) setCustomImageUrl("");
      });
    return () => {
      alive = false;
    };
  }, [preset, backdrop.imageFile]);

  useEffect(() => {
    if (preset !== "bayer-wave" && bayerOffscreenRef.current) {
      bayerOffscreenRef.current.canvas.width = 0;
      bayerOffscreenRef.current.canvas.height = 0;
      bayerOffscreenRef.current = null;
    }
  }, [preset]);

  useEffect(() => {
    return () => {
      if (bayerOffscreenRef.current) {
        bayerOffscreenRef.current.canvas.width = 0;
        bayerOffscreenRef.current.canvas.height = 0;
        bayerOffscreenRef.current = null;
      }
    };
  }, []);

  const isProcedural = isProceduralBackdropPreset(preset);

  useEffect(() => {
    if (!isProcedural || !CAN_DRAW_CANVAS()) return;
    const container = rootRef.current;
    const canvas = canvasRef.current;
    if (!container || !canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const motionQuery =
      typeof window !== "undefined" && typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)")
        : null;
    let rafId = 0;
    let lastDrawAt = 0;
    let phaseAt = performance.now();
    let lastWidth = 0;
    let lastHeight = 0;
    let lastDpr = 0;
    let disposed = false;
    let scrollDirty = false;
    let wasBlocked = false;
    const parallaxEnabled = (): boolean =>
      !preview && backdrop.parallax && !motionQuery?.matches;

    const shouldBlockRender = (): boolean => {
      if (!preview) {
        if (
          typeof window !== "undefined" &&
          /^#\/(?:settings|p\/)/i.test(window.location.hash)
        ) {
          return true;
        }
        if (container.closest(".invisible") !== null) {
          return true;
        }
      }
      return false;
    };

    const shouldAnimateTime = (): boolean => backdrop.speed > 0 && !motionQuery?.matches;

    // Canvas drawing can stop while hidden, while the animation uses elapsed time.
    const advancePhase = (now: number): void => {
      if (!shouldAnimateTime()) {
        phaseRef.current = STATIC_PHASE;
      } else if (now > phaseAt) {
        phaseRef.current += ((now - phaseAt) / 1000) * (backdrop.speed / 50) * 0.95;
      }
      phaseAt = Math.max(now, phaseAt);
    };

    const paintFrame = (now: number, force = false): void => {
      const rect = container.getBoundingClientRect();
      const width = rect.width || container.clientWidth || 0;
      const height = rect.height || container.clientHeight || 0;
      if (width <= 0 || height <= 0) return;

      const deviceDpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
      const dpr = backdropCanvasDpr(preset, deviceDpr);
      if (
        force ||
        Math.abs(width - lastWidth) > 0.5 ||
        Math.abs(height - lastHeight) > 0.5 ||
        dpr !== lastDpr
      ) {
        lastWidth = width;
        lastHeight = height;
        lastDpr = dpr;
        canvas.width = Math.max(1, Math.round(width * dpr));
        canvas.height = Math.max(1, Math.round(height * dpr));
        canvas.style.width = `${width}px`;
        canvas.style.height = `${height}px`;
      }

      advancePhase(now);
      lastDrawAt = now;

      const scrollY = parallaxEnabled() ? scrollTopRef.current * PARALLAX_FACTOR : 0;

      ctx.save();
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, width, height);
      renderPreset(
        ctx,
        preset,
        {
          width,
          height,
          phase: phaseRef.current,
          scrollY,
          baseAlpha: (isDark ? 0.72 : 0.66) * (backdrop.opacity / 100),
          scaleNorm: (backdrop.scale - 20) / 80,
          scrim: backdrop.scrim,
          preview,
          isDark,
          primary: primaryRgb,
          secondary: secondaryRgb,
          tertiary: tertiaryRgb,
        },
        bayerOffscreenRef,
      );
      ctx.restore();
    };

    const tick = (now: number): void => {
      rafId = 0;
      if (disposed || shouldBlockRender()) {
        wasBlocked = true;
        scrollDirty = false;
        return;
      }
      wasBlocked = false;
      const ts = Number.isFinite(now) ? now : performance.now();
      const animateTime = shouldAnimateTime();
      const frameStepMs = throttledRef.current && !preview ? STREAMING_FRAME_STEP_MS : FRAME_STEP_MS;
      if (lastDrawAt === 0 || ts < lastDrawAt || ts - lastDrawAt >= frameStepMs) {
        scrollDirty = false;
        paintFrame(ts);
      }
      if (animateTime || scrollDirty) {
        rafId = window.requestAnimationFrame(tick);
      }
    };

    const scheduleOrDrawOnce = (force = false): void => {
      if (disposed) return;
      const blocked = shouldBlockRender();
      const resumed = wasBlocked && !blocked;
      wasBlocked = blocked;
      if (!blocked && (force || resumed)) {
        scrollDirty = false;
        paintFrame(performance.now(), force);
      }
      if (blocked || (!shouldAnimateTime() && !scrollDirty)) {
        if (rafId) {
          window.cancelAnimationFrame(rafId);
          rafId = 0;
        }
      } else if (!rafId) {
        rafId = window.requestAnimationFrame(tick);
      }
    };

    const existingScroller = findTimelineScroller(container.parentElement);
    if (existingScroller) {
      scrollTopRef.current = existingScroller.scrollTop || 0;
    }

    scheduleOrDrawOnce(true);

    const observer =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => scheduleOrDrawOnce(true))
        : null;
    observer?.observe(container);

    const onStateChange = () => scheduleOrDrawOnce(false);
    const onMotionChange = () => {
      if (!shouldAnimateTime()) phaseRef.current = STATIC_PHASE;
      phaseAt = performance.now();
      scheduleOrDrawOnce(true);
    };
    const unsubRoute = subscribeBackdropRouteChange(onStateChange);
    window.addEventListener("hashchange", onStateChange);
    window.addEventListener("popstate", onStateChange);
    motionQuery?.addEventListener("change", onMotionChange);

    const scope = !preview ? container.parentElement : null;
    const onScroll = (event: Event): void => {
      if (!parallaxEnabled() || !isTimelineScrollTarget(event.target)) return;
      scrollTopRef.current = event.target.scrollTop || 0;
      if (shouldBlockRender()) return;
      if (!shouldAnimateTime()) {
        scrollDirty = true;
        if (!rafId) {
          rafId = window.requestAnimationFrame(tick);
        }
      }
    };
    if (scope && backdrop.parallax) {
      scope.addEventListener("scroll", onScroll, { capture: true, passive: true });
    }

    let attrObserver: MutationObserver | null = null;
    if (!preview && typeof MutationObserver !== "undefined") {
      attrObserver = new MutationObserver(onStateChange);
      let node: HTMLElement | null = container.parentElement;
      for (let depth = 0; node && depth < 6; depth += 1) {
        attrObserver.observe(node, { attributes: true, attributeFilter: ["class"] });
        node = node.parentElement;
      }
    }

    return () => {
      advancePhase(performance.now());
      disposed = true;
      if (rafId) window.cancelAnimationFrame(rafId);
      unsubRoute();
      observer?.disconnect();
      attrObserver?.disconnect();
      window.removeEventListener("hashchange", onStateChange);
      window.removeEventListener("popstate", onStateChange);
      motionQuery?.removeEventListener("change", onMotionChange);
      scope?.removeEventListener("scroll", onScroll, { capture: true });
    };
  }, [
    backdrop.opacity,
    backdrop.parallax,
    backdrop.scale,
    backdrop.scrim,
    backdrop.speed,
    isDark,
    isProcedural,
    preset,
    preview,
    primaryRgb,
    secondaryRgb,
    tertiaryRgb,
  ]);

  // Passive scroll parallax for custom local wallpapers (`custom-image`).
  useEffect(() => {
    if (preview || preset !== "custom-image" || !customImageUrl) return;
    const container = rootRef.current;
    const imgEl = imageLayerRef.current;
    if (!container || !imgEl) return;

    const motionQuery =
      typeof window !== "undefined" && typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)")
        : null;

    const parallaxOn = (): boolean => backdrop.parallax && !motionQuery?.matches;

    const applyImageTransform = (): void => {
      const scrollTop = parallaxOn() ? scrollTopRef.current : 0;
      if (backdrop.fit === "repeat") {
        imgEl.style.backgroundPosition = `center ${-Math.round(scrollTop * 0.12)}px`;
        imgEl.style.transform = backdrop.blur > 0 ? "scale(1.06)" : "";
        return;
      }
      imgEl.style.backgroundPosition = "center";
      if (parallaxOn() && backdrop.fit !== "contain") {
        const shiftY = -Math.atan(scrollTop / 1400) * 14;
        const scale = backdrop.blur > 0 ? 1.11 : 1.07;
        imgEl.style.transform = `translate3d(0, ${shiftY.toFixed(1)}px, 0) scale(${scale})`;
      } else if (parallaxOn() && backdrop.fit === "contain") {
        const shiftY = -Math.atan(scrollTop / 1400) * 8;
        imgEl.style.transform =
          backdrop.blur > 0
            ? `translate3d(0, ${shiftY.toFixed(1)}px, 0) scale(1.06)`
            : `translate3d(0, ${shiftY.toFixed(1)}px, 0)`;
      } else {
        imgEl.style.transform = backdrop.blur > 0 ? "scale(1.06)" : "";
      }
    };

    const existing = findTimelineScroller(container.parentElement);
    if (existing) {
      scrollTopRef.current = existing.scrollTop || 0;
    }
    applyImageTransform();

    if (!parallaxOn()) return;
    const scope = container.parentElement;
    if (!scope) return;

    let rafId = 0;
    const onScroll = (event: Event): void => {
      if (!isTimelineScrollTarget(event.target)) return;
      scrollTopRef.current = event.target.scrollTop || 0;
      if (rafId) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = 0;
        applyImageTransform();
      });
    };

    scope.addEventListener("scroll", onScroll, { capture: true, passive: true });
    const onMotionChange = () => applyImageTransform();
    motionQuery?.addEventListener("change", onMotionChange);

    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      scope.removeEventListener("scroll", onScroll, { capture: true });
      motionQuery?.removeEventListener("change", onMotionChange);
    };
  }, [backdrop.blur, backdrop.fit, backdrop.parallax, customImageUrl, preset, preview]);

  if (preset === "none") return null;

  // Custom images get smooth linear veils (0 at scrim=0 -> protective at scrim=100);
  // procedural presets already apply `corridorAttenuation` inside Canvas so they
  // skip the redundant DOM veil instead of double-dimming.
  const isCustomImage = preset === "custom-image";
  const globalImageVeilPct = Math.round(backdrop.scrim * 0.38);
  const imageCorridorPct = Math.round(backdrop.scrim * 0.52);

  return (
    <div
      ref={rootRef}
      aria-hidden="true"
      data-conversation-backdrop={preset}
      className={cx(
        "pointer-events-none absolute inset-0 overflow-hidden select-none",
        preview ? "z-0" : "-z-10",
        className,
      )}
    >
      {isProcedural && <canvas ref={canvasRef} className="block h-full w-full" />}
      {isCustomImage && customImageUrl && (
        <>
          <div
            ref={imageLayerRef}
            data-backdrop-layer="custom-image"
            className="pointer-events-none absolute inset-0 transition-opacity duration-200"
            style={{
              backgroundImage: `url("${customImageUrl}")`,
              backgroundSize:
                backdrop.fit === "contain"
                  ? "contain"
                  : backdrop.fit === "repeat"
                    ? "auto"
                    : "cover",
              backgroundRepeat: backdrop.fit === "repeat" ? "repeat" : "no-repeat",
              backgroundPosition: "center",
              opacity: Math.max(0.1, backdrop.opacity / 100),
              filter: backdrop.blur > 0 ? `blur(${backdrop.blur}px)` : undefined,
              transform: backdrop.blur > 0 ? "scale(1.06)" : undefined,
            }}
          />
          {globalImageVeilPct > 0 && (
            <div
              data-backdrop-layer="image-polarity-veil"
              className="pointer-events-none absolute inset-0"
              style={{
                backgroundColor: `color-mix(in srgb, var(--color-background-primary-default) ${globalImageVeilPct}%, transparent)`,
              }}
            />
          )}
          {imageCorridorPct > 0 && (
            <div
              data-backdrop-layer="corridor-veil"
              className="pointer-events-none absolute inset-0"
              style={{
                background: `linear-gradient(90deg, transparent 0%, color-mix(in srgb, var(--color-background-primary-default) ${imageCorridorPct}%, transparent) 22%, color-mix(in srgb, var(--color-background-primary-default) ${imageCorridorPct}%, transparent) 78%, transparent 100%)`,
              }}
            />
          )}
        </>
      )}
    </div>
  );
});
