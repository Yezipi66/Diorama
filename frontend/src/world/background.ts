/** 背景图的最长边（像素）。再大只是多占库空间，屏幕上看不出区别。 */
export const BACKGROUND_MAX_EDGE = 1920;

/**
 * 把用户选的图片压成 JPEG data URL：最长边不超过 [`BACKGROUND_MAX_EDGE`]。
 *
 * 背景存在库里，原图动辄几 MB；压一遍既省空间，读出来也快。
 */
export async function imageFileToDataUrl(file: File, maxEdge = BACKGROUND_MAX_EDGE): Promise<string> {
  const source = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error("图片读取失败"));
    reader.readAsDataURL(file);
  });
  const image = await new Promise<HTMLImageElement>((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("图片无法解码"));
    img.src = source;
  });
  const scale = Math.min(1, maxEdge / Math.max(image.naturalWidth || 1, image.naturalHeight || 1));
  const width = Math.max(1, Math.round((image.naturalWidth || 1) * scale));
  const height = Math.max(1, Math.round((image.naturalHeight || 1) * scale));
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (!ctx) return source;
  ctx.drawImage(image, 0, 0, width, height);
  return canvas.toDataURL("image/jpeg", 0.85);
}
