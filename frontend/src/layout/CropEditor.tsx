import { useRef, useState, useCallback, useEffect } from "react";
import { clampCrop, moveCrop, resizeCrop, type AvatarCrop } from "../character/portrait";

/**
 * 立绘 / 头像裁剪器（重写版——可拖、可缩放、可预设比例）。
 *
 * 非破坏性：只记录一个裁剪框（`AvatarCrop`，比例坐标 0..1），原图 dataUrl 不动。
 * 立绘和头像各用一个框，都存进 `PortraitAsset`——"截取立绘"改 `crop` 框、
 * "截取头像"改 `avatar` 框，都基于同一张原图，随时能重新裁。
 *
 * 交互（本版重写，修复旧版"不能拖/不能缩"）：
 * - 旧版 pointer capture 挂在裁剪框上、move 又挂最外层遮罩，事件算错 → 拖不动
 * - 新版：pointer capture 统一挂**舞台**，move/up 都在舞台层处理，
 *   dx/dy 按舞台实际宽高（rect）换算成图盒子比例，喂 moveCrop/resizeCrop
 * - 头像强制 1:1；立绘框可任意比例 + 预设比例按钮（1:1 / 3:4 / 2:3 / 4:3 / 16:9）
 */

export interface CropEditorProps {
  /** 原图 dataUrl（裁剪基于它，不被裁剪动作改动）。 */
  src: string;
  /** 初始裁剪框（打开时从它起步）。 */
  initial: AvatarCrop;
  /** 固定 1:1（头像用）；立绘可任意比例就传 false。 */
  square: boolean;
  /** 白底转透明：勾选时裁剪器内实时预览 + 确认时输出白底→透明。 */
  stripWhiteBg: boolean;
  onToggleStripWhiteBg: () => void;
  /** 确认裁剪：回传新框 + 是否白底转透明。 */
  onConfirm: (crop: AvatarCrop, stripWhiteBg: boolean) => void;
  /** 取消。 */
  onCancel: () => void;
}

/** 立绘框的预设宽高比（w:h）。 */
const PRESETS: { label: string; w: number; h: number }[] = [
  { label: "1:1", w: 1, h: 1 },
  { label: "3:4", w: 3, h: 4 },
  { label: "2:3", w: 2, h: 3 },
  { label: "4:3", w: 4, h: 3 },
  { label: "16:9", w: 16, h: 9 },
];

const STAGE_W = 480; // 显示阶段宽度（CSS px），高度按原图比例算；旧版 320 太小（用户指出）

/**
 * 按预设宽高比生成一个"贴合 current、居中"的框。
 *
 * 框坐标是图盒子 0..1（x,y,size）。图盒子屏幕宽高比 = imgAspect（naturalWidth/naturalHeight）。
 * 框在屏幕上要"看起来 w:h"，就得：
 *   屏幕像素宽/屏幕像素高 = w/h
 *   屏幕像素宽 = sizeW * STAGE_W ; 屏幕像素高 = sizeH * stageH(=STAGE_W/imgAspect)
 *   → sizeW / (sizeH/imgAspect) = w/h  →  sizeH = sizeW * imgAspect * h / w
 * 面积保持 ≈ current.size²（缩放感），解出 sizeW、sizeH，夹紧到图盒子内。
 */
function cropForRatio(
  current: AvatarCrop,
  w: number,
  h: number,
  imgAspect: number,
): AvatarCrop {
  const targetArea = current.size * current.size;
  const sizeW = Math.sqrt((targetArea * w) / (imgAspect * h));
  const sizeH = sizeW * imgAspect * (h / w);
  const size = Math.max(0.05, Math.min(1, Math.min(sizeW, sizeH, 1)));
  const cx = current.x + current.size / 2;
  const cy = current.y + current.size / 2;
  return clampCrop({
    size,
    x: Math.min(1 - size, Math.max(0, cx - size / 2)),
    y: Math.min(1 - size, Math.max(0, cy - size / 2)),
  });
}

export function CropEditor({ src, initial, square, stripWhiteBg: stripWhiteBgProp, onToggleStripWhiteBg, onConfirm, onCancel }: CropEditorProps) {
  const [crop, setCrop] = useState<AvatarCrop>(() => (square ? ensureSquare(initial) : clampCrop(initial)));
  const [stageH, setStageH] = useState(STAGE_W);
  const [imgAspect, setImgAspect] = useState(1);
  const [drag, setDrag] = useState<{ mode: "move" | "corner"; sx: number; sy: number; base: AvatarCrop } | null>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const imgRef = useRef<HTMLImageElement>(null);

  // 原图比例：量 natural 尺寸（用于预设换算 + 阶段高度）
  useEffect(() => {
    const img = new Image();
    img.onload = () => {
      const a = img.naturalWidth / Math.max(1, img.naturalHeight);
      setImgAspect(a);
      const h = Math.max(160, Math.round((STAGE_W * img.naturalHeight) / Math.max(1, img.naturalWidth)));
      setStageH(h);
    };
    img.src = src;
  }, [src]);

  const boxSize = STAGE_W * crop.size;
  const boxLeft = STAGE_W * crop.x;
  const boxTop = stageH * crop.y;

  // 按下：在舞台层捕获（框在舞台里，capture 放舞台才能收 move）。
  const onDown = useCallback(
    (e: React.PointerEvent, mode: "move" | "corner") => {
      e.preventDefault();
      e.stopPropagation();
      stageRef.current?.setPointerCapture(e.pointerId);
      setDrag({ mode, sx: e.clientX, sy: e.clientY, base: crop });
    },
    [crop],
  );

  const onMove = useCallback(
    (e: React.PointerEvent) => {
      if (!drag || !stageRef.current) return;
      const rect = stageRef.current.getBoundingClientRect();
      const dx = (e.clientX - drag.sx) / rect.width;
      const dy = (e.clientY - drag.sy) / rect.height;
      if (drag.mode === "move") {
        setCrop(moveCrop(drag.base, dx, dy));
      } else {
        // 角点缩放：向右下拖放大（dx>0）、向左上拖缩小（dx<0）
        const factor = 1 + dx * 1.5;
        const nextSize = Math.max(0.05, Math.min(1, drag.base.size * factor));
        setCrop(resizeCrop(drag.base, nextSize / drag.base.size));
      }
    },
    [drag],
  );

  const onUp = useCallback(() => setDrag(null), []);

  const applyPreset = (w: number, h: number) => {
    setCrop((c) => cropForRatio(c, w, h, imgAspect));
  };

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 2000,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        background: "oklch(0 0 0 / 0.6)",
      }}
      onClick={onCancel}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        style={{
          background: "var(--cm-bg-canvas, #0d0d10)",
          border: "1px solid var(--cm-edge-border, rgba(255,255,255,0.12))",
          borderRadius: 12,
          padding: 18,
          maxWidth: 600,
        }}
      >
        <div style={{ fontSize: 13, color: "var(--cm-fg, #f0f0f0)", marginBottom: 10, fontWeight: 600 }}>
          {square ? "截取头像（1:1）" : "截取立绘"}
        </div>

        {/* 预设比例（立绘模式） */}
        {!square && (
          <div style={{ display: "flex", gap: 6, marginBottom: 10, flexWrap: "wrap" }}>
            {PRESETS.map((p) => (
              <button
                key={p.label}
                onClick={() => applyPreset(p.w, p.h)}
                style={{
                  padding: "3px 10px",
                  fontSize: 11,
                  borderRadius: 5,
                  border: "1px solid var(--cm-edge-border, rgba(255,255,255,0.12))",
                  background: "transparent",
                  color: "var(--cm-fg-muted, #9a9aa0)",
                  cursor: "pointer",
                }}
              >
                {p.label}
              </button>
            ))}
          </div>
        )}

        {/* 舞台：原图 + 裁剪框。pointer 事件统一在舞台层 */}
        <div
          ref={stageRef}
          onPointerMove={onMove}
          onPointerUp={onUp}
          onPointerCancel={onUp}
          style={{
            position: "relative",
            width: STAGE_W,
            height: stageH,
            overflow: "hidden",
            borderRadius: 8,
            touchAction: "none",
          }}
        >
          <img
            ref={imgRef}
            src={src}
            alt=""
            draggable={false}
            style={{
              position: "absolute",
              inset: 0,
              width: "100%",
              height: "100%",
              objectFit: "cover",
              userSelect: "none",
              pointerEvents: "none",
            }}
          />
          {/* 裁剪框 */}
          <div
            onPointerDown={(e) => onDown(e, "move")}
            style={{
              position: "absolute",
              left: boxLeft,
              top: boxTop,
              width: boxSize,
              height: boxSize,
              border: "2px solid var(--cm-accent, #4a9eff)",
              boxShadow: "0 0 0 9999px rgba(0,0,0,0.45)",
              cursor: "move",
              borderRadius: 2,
              touchAction: "none",
            }}
          >
            {/* 角点（右下角拖缩放） */}
            <div
              onPointerDown={(e) => onDown(e, "corner")}
              style={{
                position: "absolute",
                right: -6,
                bottom: -6,
                width: 14,
                height: 14,
                background: "var(--cm-accent, #4a9eff)",
                border: "1px solid #fff",
                borderRadius: 3,
                cursor: "nwse-resize",
                touchAction: "none",
              }}
            />
          </div>
        </div>

        {/* 白底转透明：裁剪时可选，勾选则输出时把白底抠成透明（原图非破坏性保留） */}
        <div style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 10 }}>
          <label
            style={{
              fontSize: 11,
              color: "var(--cm-fg-muted, #9a9aa0)",
              display: "inline-flex",
              alignItems: "center",
              gap: 5,
              cursor: "pointer",
              userSelect: "none",
            }}
            title="勾选后，输出时把白底/近白底像素抠成透明，人物保留（边缘柔化）。原图保留，可随时重做"
          >
            <input
              type="checkbox"
              checked={stripWhiteBgProp}
              onChange={onToggleStripWhiteBg}
              style={{ margin: 0, accentColor: "var(--cm-accent, #4a9eff)" }}
            />
            白底转透明
          </label>
        </div>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 14 }}>
          <button
            onClick={onCancel}
            style={{
              padding: "5px 14px",
              fontSize: 12,
              border: "1px solid var(--cm-edge-border, rgba(255,255,255,0.12))",
              background: "transparent",
              color: "var(--cm-fg-muted, #9a9aa0)",
              borderRadius: 6,
              cursor: "pointer",
            }}
          >
            取消
          </button>
          <button
            onClick={() => onConfirm(crop, stripWhiteBgProp)}
            style={{
              padding: "5px 16px",
              fontSize: 12,
              border: "none",
              background: "var(--cm-accent, #4a9eff)",
              color: "#fff",
              borderRadius: 6,
              cursor: "pointer",
            }}
          >
            确定
          </button>
        </div>
      </div>
    </div>
  );
}

/** 头像框强制 1:1：取当前 size 的等比方框，居中到原框中心。 */
function ensureSquare(c: AvatarCrop): AvatarCrop {
  const size = Math.min(c.size, 1);
  const cx = c.x + c.size / 2;
  const cy = c.y + c.size / 2;
  return clampCrop({ size, x: cx - size / 2, y: cy - size / 2 });
}
