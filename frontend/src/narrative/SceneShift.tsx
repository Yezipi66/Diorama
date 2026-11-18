/**
 * 场景切换行 —— 故事从一处换到另一处。
 *
 * 它是**标记**，不是谁说的话：比环境段小一号（13.5 → 12），暗字，路径加粗，
 * 上下各留一行。和现有的三种文字样式分开用：
 *
 * | 元素 | 样式 |
 * | --- | --- |
 * | 台词 | 衬线 15.5px，正常色 |
 * | 动作 / 环境 | 衬线 13.5px 斜体，左侧竖条 |
 * | 用户输入 | 气泡，主色左侧竖条 |
 * | **场景切换** | **12px，暗色，路径加粗，上下各一行留白** |
 *
 * 不用左侧竖条：那是环境段的形状；不做气泡：那是用户的形状。留白 + 居中，
 * 读起来像“换场”，不像“有人说话”。
 */
export const SCENE_SHIFT_CLASS =
  "my-3 text-center text-[12px] leading-relaxed text-muted-foreground";

/** 路径本身加重一档，让地名从说明句里跳出来。 */
const PATH_CLASS = "font-semibold text-foreground/80";

export function SceneShift({ from, to }: { from: string; to: string }) {
  //  同一处不算切换：调用方按簇判断，不该把「没变」递进来；这里再挡一次，
  //  免得界面上出现一行「由石阶切换至石阶」。
  if (!from || !to || from === to) return null;
  return (
    <div className={SCENE_SHIFT_CLASS}>
      场景由 <span className={PATH_CLASS}>{from}</span> 切换至{" "}
      <span className={PATH_CLASS}>{to}</span>
    </div>
  );
}
