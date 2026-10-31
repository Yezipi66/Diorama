import { useRef, useState, useCallback, useEffect } from "react";
import { clampCrop, moveCrop, resizeCrop, type AvatarCrop } from "../character/portrait";

/**
 * 立绘 / 头像裁剪器。
 *
 * 非破坏性：只记录一个裁剪框（`AvatarCrop`，比例坐标 0..1），原图 dataUrl 不动。
 * 立绘和头像各用一个框，都存进 `PortraitAsset`——"截取立绘"改 `crop` 框、
 * "截取头像"改 `avatar` 框，都基于同一张原图，随时能重新裁。
 *
 * 框可拖（moveCrop）、可拖角缩放（resizeCrop），坐标全程用图片自身比例，
 * 画框随窗口变宽不滑离（见 `AvatarCrop` 的注释）。
 */

export interface CropEditorProps {
  /** 原图 dataUrl（裁剪基于它，不被裁剪动作改动）。 */
  src: string;
  /** 初始裁剪框（打开时从它起步）。 */
  initial: AvatarCrop;
  /** 固定 1:1（头像用）；立绘框可任意比例就传 false。 */
  square: boolean;
  /** 确认裁剪：回传新框。 */
  onConfirm: (crop: AvatarCrop) => void;
  /** 取消。 */
  onCancel: () => void;
}

const STAGE_W = 320; // 显示阶段宽度（CSS px），高度按图比例算

export function CropEditor({ src, initial, square, onConfirm, onCancel }: CropEditorProps) {
  const [crop, setCrop] = useState<AvatarCrop>(() => (square ? ensureSquare(initial) : clampCrop(initial)));
  const [stageH, setStageH] = useState(STAGE_W);
  const [drag, setDrag] = useState<{ mode: "move" | "corner"; sx: number; sy: number; base: AvatarCrop } | null>(null);
  const stageRef = useRef<HTMLDivElement>(null);

  // 按原图比例算阶段高度（需要原图 natural 尺寸，这里用 onload 量）
  const imgRef = useRef<HTMLImageElement>(null);
  useEffect(() => {
    const img = new Image();
    img.onload = () => {
      const h = Math.max(160, Math.round((STAGE_W * img.naturalHeight) / img.naturalWidth));
      setStageH(h);
    };
    img.src = src;
  }, [src]);

  const boxSize = STAGE_W * crop.size;
  const boxLeft = STAGE_W * crop.x;
  const boxTop = stageH * crop.y;

  // 指针事件统一换算成"图片比例位移"，喂给 moveCrop/resizeCrop。
  const onPointerDown = useCallback(
    (e: React.PointerEvent, mode: "move" | "corner") => {
      e.preventDefault();
      (e.target as HTMLElement).setPointerCapture(e.pointerId);
      setDrag({ mode, sx: e.clientX, sy: e.clientY, base: crop });
    },
    [crop],
  );

  const onPointerMove = useCallback(
    (e: React.PointerEvent) => {
      if (!drag || !stageRef.current) return;
      const rect = stageRef.current.getBoundingClientRect();
      const dx = (e.clientX - drag.sx) / rect.width; // 横向占图宽比例
      const dy = (e.clientY - drag.sy) / stageH; // 纵向占图高比例
      if (drag.mode === "move") {
        setCrop(moveCrop(drag.base, dx, dy));
      } else {
        // 角点缩放：向右下拖放大、向左上拖缩小（dx 主导）。
        const scale = Math.max(0.05, Math.min(1, drag.base.size * (1 + dx * 1.2)));
        setCrop(resizeCrop(drag.base, scale / drag.base.size));
      }
    },
    [drag, stageH],
  );

  const onPointerUp = useCallback(() => setDrag(null), []);

  // 撤销：拖完回 base
  const onDragEnd = () => setDrag(null);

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
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
    >
      <div
        style={{
          background: "var(--cm-bg-canvas, #0d0d10)",
          border: "1px solid var(--cm-edge-border, rgba(255,255,255,0.12))",
          borderRadius: 12,
          padding: 18,
          maxWidth: 420,
        }}
      >
        <div style={{ fontSize: 13, color: "var(--cm-fg, #f0f0f0)", marginBottom: 12, fontWeight: 600 }}>
          {square ? "截取头像（1:1）" : "截取立绘"}
        </div>

        {/* 阶段：原图 + 裁剪框 */}
        <div
          ref={stageRef}
          style={{ position: "relative", width: STAGE_W, height: stageH, overflow: "hidden", borderRadius: 8 }}
        >
          <img
            ref={imgRef}
            src={src}
            alt=""
            draggable={false}
            style={{ position: "absolute", inset: 0, width: "100%", height: "100%", objectFit: "cover", userSelect: "none" }}
          />
          {/* 裁剪框 */}
          <div
            onPointerDown={(e) => onPointerDown(e, "move")}
            onPointerMove={onPointerMove}
            onPointerUp={onDragEnd}
            style={{
              position: "absolute",
              left: boxLeft,
              top: boxTop,
              width: boxSize,
              height: square ? boxSize : boxSize, // square 时高度=宽度
              border: "2px solid var(--cm-accent, #4a9eff)",
              boxShadow: "0 0 0 9999px rgba(0,0,0,0.45)",
              cursor: "move",
              borderRadius: 2,
            }}
          >
            {/* 角点（右下角拖缩放） */}
            <div
              onPointerDown={(e) => onPointerDown(e, "corner")}
              onPointerMove={onPointerMove}
              onPointerUp={onDragEnd}
              style={{
                position: "absolute",
                right: -5,
                bottom: -5,
                width: 12,
                height: 12,
                background: "var(--cm-accent, #4a9eff)",
                borderRadius: 3,
                cursor: "nwse-resize",
              }}
            />
          </div>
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
            onClick={() => onConfirm(crop)}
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
