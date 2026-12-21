import { useEffect, useState } from "react";

/**
 * 把后端英文包裹层换成中文前缀；细节原样保留。
 *
 * 后端 `Display` 是英文日志（`generated card failed validation: …`），跨进程边界
 * 不该把英文句子直接摆给用户；校验细节本身是中文（或 serde 的字段名），保留它
 * 才能让人知道该改哪一行。
 */
export function explainGenerationError(raw: string): string {
  const text = raw.trim();
  const rules: ReadonlyArray<readonly [string, string]> = [
    ["generated card failed validation: ", "角色卡未通过校验："],
    ["card generation model call failed: ", "生成角色卡的模型调用失败："],
    ["cannot build the model hub: ", "模型服务初始化失败："],
    ["staging the generated card failed: ", "角色卡保存失败："],
    ["card role not configured", "角色卡通道未配置："],
  ];
  for (const [prefix, chinese] of rules) {
    if (text.startsWith(prefix)) return `${chinese}${text.slice(prefix.length)}`;
  }
  //  传输层失败（reqwest 的连接错误）：真机上最常见的是网络波动。
  //  这是 contains 匹配 —— 这个错误可能被任何一层调用包在任何位置。
  if (text.includes("chat model transport failed") || text.includes("error sending request")) {
    return "连接模型服务失败（网络原因），可直接重试；连续失败时检查模型服务的连接设置。";
  }
  const noCard = text.match(/^no card written within (\d+) rounds; last reply: ([\s\S]*)$/);
  if (noCard) {
    return `模型在 ${noCard[1]} 次尝试内没有提交完整卡体。最后一条回复：${noCard[2]}`;
  }
  return text;
}

/** 生成中的不确定进度条：没有可读的真实进度，只用动起来表示“还在等”。 */
export function GeneratingProgress({ label = "正在生成角色卡" }: { label?: string }) {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => setSeconds((n) => n + 1), 1000);
    return () => clearInterval(timer);
  }, []);
  return (
    <div style={{ padding: "4px 0" }}>
      <div className="cm-progress-track" aria-hidden="true">
        <div className="cm-progress-bar" />
      </div>
      <div className="mt-1 text-text-caption text-primary" role="status" >
        {label} · 已用 {seconds} 秒
      </div>
    </div>
  );
}
