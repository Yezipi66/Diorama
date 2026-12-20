import { useRef, useState, useCallback, useEffect } from "react";
import {
  clampCrop,
  moveCrop,
  resizeCrop,
  moveRect,
  cornerResizeRect,
  rectForRatio,
  normalizeRectCrop,
  type AvatarCrop,
  type RectCrop,
} from "../character/portrait";

/**
 * 立绘 / 头像裁剪器（重写版——可拖、可缩放、可预设比例、立绘可自由裁剪）。
 *
 * 非破坏性：只记录一个裁剪框，原图 dataUrl 不动。立绘和头像各用一个框，都存进
 * `PortraitAsset`——"截取立绘"改 `crop` 框（自由矩形 `RectCrop`，宽/高独立，
 * 能裁任意比例）、"截取头像"改 `avatar` 框（1:1 `AvatarCrop`，圆头像必须方形），
 * 都基于同一张原图，随时能重新裁。
 *
 * 交互：
 * - pointer capture 统一挂**舞台**，move/up 都在舞台层处理，
 *   dx/dy 按舞台实际宽高（rect）换算成图盒子比例
 * - 头像（`square`）固定 1:1；立绘（`!square`）自由矩形——右下角句柄水平位移
 *   改宽、垂直位移改高，互不牵连，拖对角线即可裁出任意 w:h
 * - 立绘另有预设比例按钮（1:1 / 3:4 / 2:3 / 4:3 / 16:9），点一下把框 snap 到
 *   该比例（居中、面积不变），之后仍可自由拖
 */

export interface CropEditorProps {
  /** 原图 dataUrl（裁剪基于它，不被裁剪动作改动）。 */
  src: string;
  /** 初始裁剪框（打开时从它起步）。头像传 `AvatarCrop`，立绘传 `RectCrop`。 */
  initial: AvatarCrop | RectCrop;
  /** 固定 1:1（头像用）；立绘自由矩形就传 false。 */
  square: boolean;
  // [废案] 白底转透明（阈值算法误伤率高）——后续 flood-fill 版本恢复。
  // stripWhiteBg: boolean;
  // onToggleStripWhiteBg: () => void;
  /** 确认裁剪：回传新框（类型跟 `square` 一致）。 */
  onConfirm: (crop: AvatarCrop | RectCrop) => void;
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

const FULL_RECT: RectCrop = { x: 0, y: 0, w: 1, h: 1 };
const FULL_SQUARE: AvatarCrop = { x: 0, y: 0, size: 1 };

export function CropEditor({ src, initial, square, onConfirm, onCancel }: CropEditorProps) {
  // 头像走方形框（1:1），立绘走自由矩形框（宽/高独立）。两个 state 各自独立，
  // 按 `square` 选用其一；互不干扰，类型也各自干净。
  const [sq, setSq] = useState<AvatarCrop>(() =>
    square ? (ensureSquare(initial as AvatarCrop) ?? FULL_SQUARE) : FULL_SQUARE,
  );
  const [rc, setRc] = useState<RectCrop>(() =>
    square ? FULL_RECT : (normalizeRectCrop(initial) ?? FULL_RECT),
  );
  const [stageH, setStageH] = useState(STAGE_W);
  const [imgAspect, setImgAspect] = useState(1);
  const [
    drag,
    setDrag,
  ] = useState<{ mode: "move" | "corner"; sx: number; sy: number; baseSq: AvatarCrop; baseRc: RectCrop } | null>(null);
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

  // 框在舞台里的几何：头像方形 / 立绘自由矩形。
  const boxLeft = STAGE_W * (square ? sq.x : rc.x);
  const boxTop = stageH * (square ? sq.y : rc.y);
  const boxW = STAGE_W * (square ? sq.size : rc.w);
  const boxH = stageH * (square ? sq.size : rc.h);

  // 按下：在舞台层捕获（框在舞台里，capture 放舞台才能收 move）。
  const onDown = useCallback(
    (e: React.PointerEvent, mode: "move" | "corner") => {
      e.preventDefault();
      e.stopPropagation();
      stageRef.current?.setPointerCapture(e.pointerId);
      setDrag({ mode, sx: e.clientX, sy: e.clientY, baseSq: sq, baseRc: rc });
    },
    [sq, rc],
  );

  const onMove = useCallback(
    (e: React.PointerEvent) => {
      if (!drag || !stageRef.current) return;
      const rect = stageRef.current.getBoundingClientRect();
      const dx = (e.clientX - drag.sx) / rect.width;
      const dy = (e.clientY - drag.sy) / rect.height;
      if (square) {
        if (drag.mode === "move") {
          setSq(moveCrop(drag.baseSq, dx, dy));
        } else {
          // 角点缩放（方形，等比）：向右下拖放大、向左上拖缩小。
          const factor = 1 + dx * 1.5;
          const nextSize = Math.max(0.05, Math.min(1, drag.baseSq.size * factor));
          setSq(resizeCrop(drag.baseSq, nextSize / drag.baseSq.size));
        }
      } else {
        if (drag.mode === "move") {
          setRc(moveRect(drag.baseRc, dx, dy));
        } else {
          // 自由裁剪核心：水平位移改宽、垂直位移改高，互不牵连。
          setRc(cornerResizeRect(drag.baseRc, dx, dy));
        }
      }
    },
    [drag, square],
  );

  const onUp = useCallback(() => setDrag(null), []);

  const applyPreset = (w: number, h: number) => {
    setRc((c) => rectForRatio(c, w, h, imgAspect));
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
        background: "var(--scrim)",
      }}
      onClick={onCancel}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        style={{
          background: "var(--background)",
          border: "1px solid var(--border)",
          borderRadius: "var(--radius-xl)",
          padding: 18,
          maxWidth: 600,
        }}
      >
        <div style={{ fontSize: "var(--text-body)", color: "var(--foreground)", marginBottom: 10, fontWeight: 600 }}>
          {square ? "截取头像（1:1）" : "截取立绘（可自由裁剪）"}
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
                  fontSize: "var(--text-caption)",
                  borderRadius: "var(--radius-md)",
                  border: "1px solid var(--border)",
                  background: "transparent",
                  color: "var(--muted-foreground)",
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
            borderRadius: "var(--radius-lg)",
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
              width: boxW,
              height: boxH,
              border: "2px solid var(--primary)",
              boxShadow: "0 0 0 9999px var(--scrim)",
              cursor: "move",
              borderRadius: "var(--radius-sm)",
              touchAction: "none",
            }}
          >
            {/* 角点（右下角拖缩放）：立绘模式水平改宽、垂直改高，可裁任意比例 */}
            <div
              onPointerDown={(e) => onDown(e, "corner")}
              style={{
                position: "absolute",
                right: -6,
                bottom: -6,
                width: 14,
                height: 14,
                background: "var(--primary)",
                border: "1px solid var(--background)",
                borderRadius: "var(--radius-sm)",
                cursor: "nwse-resize",
                touchAction: "none",
              }}
            />
          </div>
        </div>

        {/* [废案] 白底转透明（阈值算法误伤率高）——后续 flood-fill 版本恢复。
        <div style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 10 }}>
          <label
            style={{
              fontSize: "var(--text-caption)",
              color: "var(--muted-foreground)",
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
              style={{ margin: 0, accentColor: "var(--primary)" }}
            />
            白底转透明
          </label>
        </div> */}
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 14 }}>
          <button
            onClick={onCancel}
            style={{
              padding: "5px 14px",
              fontSize: "var(--text-xs)",
              border: "1px solid var(--border)",
              background: "transparent",
              color: "var(--muted-foreground)",
              borderRadius: "var(--radius-md)",
              cursor: "pointer",
            }}
          >
            {square ? "取消" : "跳过"}
          </button>
          <button
            onClick={() => onConfirm(square ? sq : rc)}
            style={{
              padding: "5px 16px",
              fontSize: "var(--text-xs)",
              border: "none",
              background: "var(--primary)",
              color: "var(--primary-foreground)",
              borderRadius: "var(--radius-md)",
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

/** 头像框强制 1:1：取当前 size 的等比方框，居中到原框中心。缺 size 就交回 null。 */
function ensureSquare(c: AvatarCrop): AvatarCrop | null {
  if (typeof c?.size !== "number") return null;
  const size = Math.min(c.size, 1);
  const cx = c.x + c.size / 2;
  const cy = c.y + c.size / 2;
  return clampCrop({ size, x: cx - size / 2, y: cy - size / 2 });
}
