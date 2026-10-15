import { useCallback, useEffect, useRef, useState } from "react";
import {
  AvatarCrop,
  PortraitAsset,
  clampCrop,
  importPortraitFile,
  moveCrop,
  resizeCrop,
} from "./portrait";

/**
 * ⭐ The left half of the character card: a portrait that is never distorted,
 * and the controls that turn a picture into an avatar.
 *
 * Two ideas live in one component on purpose. The avatar is *derived* from the
 * portrait, so a user who picks a new picture must be able to re-crop it
 * without leaving the frame; a separate avatar picker would put a second image
 * of the same person on screen at a moment the two could disagree.
 */
export function PortraitPanel({
  asset,
  onAssetChange,
  onClear,
  saveError,
}: {
  asset: PortraitAsset | null;
  onAssetChange: (a: PortraitAsset) => void;
  onClear: () => void;
  saveError: string | null;
}) {
  const [cropping, setCropping] = useState(false);
  const [draft, setDraft] = useState<AvatarCrop | null>(null);
  const [importError, setImportError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);

  // While cropping, the circle previews the draft; everywhere else the asset is
  // the truth. One source with two readers, rather than a crop state that has
  // to be reconciled with the asset after every drag.
  const shown: AvatarCrop | null =
    (cropping ? draft ?? asset?.avatar : asset?.avatar) ?? null;

  const pick = async (file: File) => {
    setBusy(true);
    const result = await importPortraitFile(file);
    setBusy(false);
    if (result.error) {
      setImportError(result.error);
      return;
    }
    setImportError(null);
    setDraft(result.asset.avatar);
    onAssetChange(result.asset);
  };

  return (
    <div className="flex flex-col items-center gap-3">
      <div className="relative">
        <PortraitFrame>
          {asset ? (
            <img
              src={asset.dataUrl}
              alt="立绘"
              className="w-full h-full object-contain"
              draggable={false}
            />
          ) : (
            /* A placeholder that keeps the frame's size. A collapsing frame
               would make "no portrait yet" look like a rendering bug, and would
               shift everything on the right the moment a picture arrived. */
            <div className="w-full h-full flex flex-col items-center justify-center gap-1 text-[var(--fg-muted)] text-center px-4">
              <div className="text-3xl opacity-30">◫</div>
              <div className="text-xs">无立绘</div>
              <div className="text-[10px] opacity-70">推荐 2:3（300×450）</div>
              <div className="text-[10px] opacity-50">任意比例皆可，不裁不拉伸</div>
            </div>
          )}
        </PortraitFrame>
        {asset && cropping && (
          <CropOverlay
            crop={shown ?? asset.avatar}
            aspect={
              asset.naturalWidth > 0 && asset.naturalHeight > 0
                ? asset.naturalWidth / asset.naturalHeight
                : null
            }
            onChange={setDraft}
          />
        )}
      </div>

      <AvatarCircle crop={shown} dataUrl={asset?.dataUrl ?? null} />

      <input
        ref={fileRef}
        type="file"
        accept="image/png,image/jpeg,image/webp"
        className="hidden"
        onChange={(e) => {
          const f = e.target.files?.[0];
          if (f) void pick(f);
          // Reset so choosing the same file twice still fires a change event.
          e.target.value = "";
        }}
      />

      <div className="flex flex-wrap gap-2 justify-center">
        <button
          onClick={() => fileRef.current?.click()}
          disabled={busy}
          className="px-2 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs transition-colors disabled:opacity-50"
        >
          {asset ? "更换立绘" : "上传立绘"}
        </button>
        {asset && (
          <>
            <button
              onClick={() => {
                // Finishing writes the draft once; starting discards whatever
                // was half-dragged, so an abandoned crop leaves no trace.
                if (cropping && shown) onAssetChange({ ...asset, avatar: shown });
                else setDraft(asset.avatar);
                setCropping(!cropping);
              }}
              className="px-2 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs transition-colors"
            >
              {cropping ? "完成框选" : "框选头像"}
            </button>
            <button
              onClick={onClear}
              className="px-2 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs text-[var(--error)] transition-colors"
            >
              移除
            </button>
          </>
        )}
      </div>

      {(importError || saveError) && (
        <div className="text-xs text-[var(--error)] text-center">{importError || saveError}</div>
      )}
      {busy && <div className="text-xs text-[var(--fg-muted)]">处理中…</div>}
    </div>
  );
}

/**
 * ⭐ The frame that decides how a picture is allowed to be shown.
 *
 * `object-fit: contain` is the whole answer to "never stretch": the image is
 * drawn at its own aspect inside the frame, and the leftover space shows the
 * frame's own background. `cover` would crop (a full-body portrait loses its
 * feet) and `fill` would distort (every ratio but the frame's becomes a
 * squashed character). The frame is a fixed 2:3 box; the picture inside it may
 * be any ratio at all and stays whole.
 */
function PortraitFrame({ children }: { children: React.ReactNode }) {
  return (
    <div
      className="relative w-[300px] h-[450px] rounded border border-[var(--edge-border)] overflow-hidden"
      style={{ background: "var(--cc-portrait-bg, var(--bg-raised))" }}
    >
      {children}
    </div>
  );
}

/**
 * ⭐ The crop box, dragged over the portrait.
 *
 * Two gestures: a drag anywhere moves the box, a drag on the corner handle
 * resizes it about its centre. A square has one meaningful size, so four resize
 * handles would be four ways to do the same operation.
 *
 * The crop is a fraction of the *picture*, and every pixel delta is divided by
 * the box the picture is actually drawn into. That matters because a 4:5
 * picture in a 2:3 frame is letterboxed: dividing by the frame instead would
 * make the box drift away from the pointer by exactly the letterbox margin, and
 * the user would be framing empty space.
 */
function CropOverlay({
  crop,
  aspect,
  onChange,
}: {
  crop: AvatarCrop;
  /** width / height of the picture, or null when it is not yet known. */
  aspect: number | null;
  onChange: (c: AvatarCrop) => void;
}) {
  const frameRef = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ width: 0, height: 0, left: 0, top: 0 });
  const drag = useRef<{ mode: "move" | "resize"; lastX: number; lastY: number } | null>(null);

  // Measured, not read during render: a ref read in render is undefined on the
  // first pass and is never re-read when the window resizes, so the crop box
  // would be positioned against a stale frame.
  useEffect(() => {
    const el = frameRef.current;
    if (!el) return;
    const measure = () => {
      const r = el.getBoundingClientRect();
      setBox(drawnBox(r.width, r.height, aspect));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [aspect]);

  const onMove = useCallback(
    (e: React.PointerEvent) => {
      const d = drag.current;
      if (!d) return;
      const dx = (e.clientX - d.lastX) / (box.width || 1);
      const dy = (e.clientY - d.lastY) / (box.height || 1);
      d.lastX = e.clientX;
      d.lastY = e.clientY;
      onChange(d.mode === "move" ? moveCrop(crop, dx, dy) : resizeCrop(crop, 1 + dx));
    },
    [box.height, box.width, crop, onChange],
  );

  const startDrag = (mode: "move" | "resize") => (e: React.PointerEvent) => {
    e.preventDefault();
    e.stopPropagation();
    drag.current = { mode, lastX: e.clientX, lastY: e.clientY };
  };

  const endDrag = useCallback(() => {
    drag.current = null;
  }, []);

  const c = clampCrop(crop);
  return (
    <div
      ref={frameRef}
      className="absolute inset-0"
      onPointerMove={onMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onPointerLeave={endDrag}
    >
      {/* The overlay covers the drawn picture, not the frame: the letterbox bars
          are not part of the image, and a dim over them would read as a crop of
          nothing. */}
      <div
        className="absolute cursor-move"
        style={{
          left: `${box.left}px`,
          top: `${box.top}px`,
          width: `${box.width}px`,
          height: `${box.height}px`,
        }}
        onPointerDown={startDrag("move")}
      >
        <div className="absolute inset-0 bg-black/55" />
        <div
          className="absolute border-2 border-[var(--accent)] pointer-events-none"
          style={{
            left: `${c.x * 100}%`,
            top: `${c.y * 100}%`,
            width: `${c.size * 100}%`,
            height: `${c.size * 100}%`,
          }}
        >
          <div
            className="absolute -right-1.5 -bottom-1.5 w-3 h-3 bg-[var(--accent)] cursor-nwse-resize pointer-events-auto"
            onPointerDown={startDrag("resize")}
          />
        </div>
        <div className="absolute bottom-1 left-0 right-0 text-center text-[10px] text-white/70 pointer-events-none">
          拖动移动 · 右下角缩放（1:1）
        </div>
      </div>
    </div>
  );
}

/** The box `object-fit: contain` actually draws the picture into. */
function drawnBox(
  frameW: number,
  frameH: number,
  aspect: number | null,
): { width: number; height: number; left: number; top: number } {
  if (!aspect || aspect <= 0 || frameW <= 0 || frameH <= 0) {
    return { width: frameW, height: frameH, left: 0, top: 0 };
  }
  if (frameW / frameH > aspect) {
    const h = frameH;
    return { width: h * aspect, height: h, left: (frameW - h * aspect) / 2, top: 0 };
  }
  const w = frameW;
  return { width: w, height: w / aspect, left: 0, top: (frameH - w / aspect) / 2 };
}

/**
 * ⭐ The 1:1 circle.
 *
 * Drawn as a clipped image rather than as `background-position` percentages: a
 * background position is a percentage of the *leftover* space, which depends on
 * the image's own size and makes the mapping indirect and easy to get subtly
 * wrong. Here the image is sized to `1 / size` of the box and offset by the
 * crop's own fractions of that box — both relative to the box, both exact.
 *
 * The box is square and the crop is square, so the image's height follows from
 * its width and nothing here can stretch a picture. The system fixes the ratio
 * at 1:1, so there is no path that could distort.
 */
function AvatarCircle({ crop, dataUrl }: { crop: AvatarCrop | null; dataUrl: string | null }) {
  if (!crop || !dataUrl) {
    return (
      <div className="w-[120px] h-[120px] rounded-full border border-[var(--edge-border)] bg-[var(--bg-raised)] flex items-center justify-center text-[var(--fg-muted)] text-xs text-center">
        无头像
      </div>
    );
  }
  const c = clampCrop(crop);
  return (
    <div className="w-[120px] h-[120px] rounded-full border border-[var(--edge-border)] overflow-hidden relative">
      <img
        src={dataUrl}
        alt="头像"
        className="absolute max-w-none"
        style={{
          width: `${(1 / c.size) * 100}%`,
          height: `${(1 / c.size) * 100}%`,
          left: `${(-c.x / c.size) * 100}%`,
          top: `${(-c.y / c.size) * 100}%`,
        }}
      />
    </div>
  );
}
