import { useEffect, useState } from "react";
import { readImageDataUrl } from "../api";
import type { MessageAttachment } from "../types/Message";

/**
 * 一条台词附带的图：缩略图排在台词下方，点击看大图。
 *
 * # 为什么懒加载
 *
 * 历史 JSON 里只有路径。一屏十几张图如果都带着 base64，那条 JSON 会大几十倍，
 * 而大多数图在屏幕外。这里按需读、读到的存在本地状态里。
 *
 * # 读不到时说什么
 *
 * 说「这张图打不开」，不画一个空框。图被手工删掉、文件损坏都会走到这里；一片
 * 空白会让人以为界面卡了，而模型其实也没看到这张图 —— 两件事都不该被藏起来。
 */
export function AttachmentStrip({
  sessionId,
  attachments,
}: {
  sessionId: string | null;
  attachments?: MessageAttachment[];
}) {
  const [urls, setUrls] = useState<Record<string, string | null>>({});
  const [open, setOpen] = useState<string | null>(null);

  useEffect(() => {
    if (!sessionId || !attachments?.length) return;
    let cancelled = false;
    for (const attachment of attachments) {
      if (attachment.path in urls) continue;
      void readImageDataUrl(sessionId, attachment.path)
        .then((url) => {
          if (!cancelled) setUrls((prev) => ({ ...prev, [attachment.path]: url }));
        })
        .catch(() => {
          if (!cancelled) setUrls((prev) => ({ ...prev, [attachment.path]: null }));
        });
    }
    return () => {
      cancelled = true;
    };
    // `urls` 故意不进依赖：它只是「已经读过的」记录，进依赖会让这个 effect
    // 每读回一张就重跑一遍。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionId, attachments]);

  // Esc 关大图。
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(null);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [open]);

  if (!attachments?.length) return null;

  return (
    <>
      <div className="mt-2 flex flex-wrap gap-2" data-testid="message-attachments">
        {attachments.map((attachment) => {
          const url = attachment.path in urls ? urls[attachment.path] : undefined;
          if (url === undefined) {
            // 还没读回来：占位尺寸按真实比例算，避免读回来时整段文字跳一下。
            const width = attachment.width > 0 ? attachment.width : 4;
            const height = attachment.height > 0 ? attachment.height : 3;
            return (
              <div
                key={attachment.path}
                className="animate-pulse rounded-md bg-muted"
                style={{ aspectRatio: `${width} / ${height}`, height: "5rem" }}
                data-testid="attachment-loading"
              />
            );
          }
          if (url === null) {
            return (
              <div
                key={attachment.path}
                className="flex h-20 items-center rounded-md border border-border-hairline px-2 text-caption text-muted-foreground"
              >
                这张图打不开
              </div>
            );
          }
          return (
            <button
              key={attachment.path}
              type="button"
              onClick={() => setOpen(url)}
              className="overflow-hidden rounded-md border border-border-hairline transition-opacity hover:opacity-90"
              aria-label="查看大图"
              title="查看大图"
            >
              <img
                src={url}
                alt="台词附带的图片"
                className="h-20 w-auto max-w-[16rem] object-cover"
                loading="lazy"
              />
            </button>
          );
        })}
      </div>

      {open ? (
        <div
          role="dialog"
          aria-label="图片"
          onClick={() => setOpen(null)}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 p-6"
        >
          <img
            src={open}
            alt="台词附带的图片"
            className="max-h-full max-w-full object-contain"
          />
        </div>
      ) : null}
    </>
  );
}
