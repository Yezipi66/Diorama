interface Props {
  /** 方形头像的 data URL；没有时回落首字。 */
  src?: string | null;
  /** 回落用的名字（取首字）。 */
  name?: string;
  /** 圆框边长（CSS px）。 */
  size: number;
  /** 圆框描边（默认 1px 发丝线；头部传 2px 主题色）。 */
  border?: string;
}

/**
 * 圆头像：显示一张方形图（通常来自 `useSquareAvatar`），没有就画首字。
 *
 * 展示层很薄——方形头像在落盘时就已经取景好了（`renderAvatarSquare` 烘焙成
 * `avatar_ref` 指向的 1:1 图），这里只负责塞进圆框，不再在浏览器里裁。
 */
export function AvatarBadge({ src, name, size, border }: Props) {
  const letter = (name ?? "").trim().slice(0, 1) || "?";
  const box: React.CSSProperties = {
    width: size,
    height: size,
    borderRadius: "50%",
    overflow: "hidden",
    flexShrink: 0,
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    border: border ?? "1px solid var(--cm-edge-border)",
    background: "var(--cm-bg-overlay)",
    color: "var(--cm-fg-muted)",
    fontSize: size * 0.44,
    fontFamily: "var(--cm-serif)",
  };

  if (src) {
    return (
      <span style={box} title={name}>
        <img
          src={src}
          alt={name ?? ""}
          style={{ width: "100%", height: "100%", objectFit: "cover", display: "block" }}
        />
      </span>
    );
  }
  return <span style={box} title={name}>{letter}</span>;
}
