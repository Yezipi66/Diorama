import { useState } from "react";
import { AlertTriangle, RotateCcw } from "lucide-react";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "../components/ui/alert-dialog";
import { Button } from "../components/ui/button";
import { Textarea } from "../components/ui/textarea";
import { resetPromptTemplate, savePromptTemplate, type PromptIssue, type PromptTemplate } from "../api";
import { droppedSlots, unknownSlots } from "./slotsIn";
import { toast } from "sonner";

/**
 * 设置页第二节：Prompt 模板可编辑。
 *
 * # 三个动作，一个都不能少
 *
 * 1. **看默认** —— 内置原文一直收在「查看默认」里，随时能和改写并排看。
 * 2. **改写并保存** —— 写到 `~/.config/diorama/prompts/<id>.txt`（后端
 *    `save_override`：临时文件 + rename，还顺手存一份「改写时的默认」，
 *    所以以后版本改了默认，界面能说「默认版本已更新」）。
 * 3. **恢复默认** —— 删掉 `<id>.txt`，`fill` 就落回内置默认。
 *
 * # 高风险，但不拦截
 *
 * 模板里有 `{%name%}` 变量（后端 `Slot`）。**删掉一个变量**意味着程序要填进去的
 * 值不再发给模型 —— 比如「封闭类目表」没了，模型就自己编词，而程序会拒收表外
 * 的词，带类目的候选记忆整条被丢掉，界面上没有任何提示。
 *
 * 所有者裁决（2026-10-21）：**提示词的每一部分都是用户的，包括输出格式**，
 * 一个改写永远不被拒绝。因此这里的做法是**把后果说清楚**，而不是拦：
 *
 * - 正在编辑时就把「你删掉了哪些变量 / 拼错了哪些变量」实时列出来
 *   （前端从默认文本里扫 `{%…%}`，见 `slotsIn`）；
 * - 保存后把**后端**返回的 issues 逐条显示 —— 那几句带着
 *   `carries` / `if_missing`（「删掉了 {%vocab%}（封闭类目表）。模型看不到…」），
 *   是权威结论；
 * - 空白改写会被后端退回默认（`TemplateIssue::Empty`），保存前就说一声。
 *
 * # 什么时候生效
 *
 * `crates/dio_cli/src/main.rs` 的 `chat()` 在**每次起 `diorama chat` 时**调
 * `prompt_templates::install_from_default_dir()`，而 `template::install` 是
 * **一次读盘、本进程不再变**（`OnceLock`）。所以：保存后
 * **下一次开新故事 / 切换会话**（也就是下一次 `start_chat` 起子进程）时生效，
 * 正在跑的那局对话用的还是它开局时读到的文本。这条时机是核实过的，不是猜的。
 */

export interface PromptSectionProps {
  /** `list_prompt_templates` 的结果。 */
  templates: PromptTemplate[];
  loading: boolean;
  /** 保存 / 恢复之后重新拉一遍列表（让界面显示盘上的真实状态）。 */
  onReload: () => Promise<void> | void;
}

export function PromptSection({ templates, loading, onReload }: PromptSectionProps) {
  return (
    <section aria-labelledby="prompts-heading" className="grid gap-3">
      <h3 id="prompts-heading" className="font-serif text-sm font-semibold">
        Prompt 模板
      </h3>

      <p className="rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs leading-relaxed">
        <AlertTriangle className="mr-1 inline size-3.5 text-amber-600" />
        <strong className="text-foreground">高风险改动。</strong>
        这里的每一段提示词直接决定模型怎么判断、怎么说话 —— 改动会改变模型行为，
        而且改坏了<strong className="text-foreground">不会报错</strong>，只会在故事里
        慢慢地不对劲。改写不拦截（提示词是你的），但改写里少了 {"{%变量%}"} 时，
        下面会立刻告诉你少了什么。保存后
        <strong className="text-foreground">下一次开新故事 / 切换会话时生效</strong>
        —— 正在跑的那局对话用的还是它开局时读到的文本。
      </p>

      {loading ? (
        <p className="text-xs text-muted-foreground">正在读盘上的模板…</p>
      ) : templates.length === 0 ? (
        <p className="text-xs text-muted-foreground">后端没有列出任何可改写的提示词。</p>
      ) : (
        <ul className="grid gap-4">
          {templates.map((template) => (
            // key 带上 source：保存 / 恢复之后 source 会变，条目重新挂载，
            // 编辑框回到「盘上现在这一版」—— 不会把上一次的草稿留在界面上。
            <li key={`${template.id}:${template.source}`}>
              <PromptEditor template={template} onReload={onReload} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function PromptEditor({
  template,
  onReload,
}: {
  template: PromptTemplate;
  onReload: () => Promise<void> | void;
}) {
  const overridden = template.source !== "builtin";
  const [draft, setDraft] = useState(template.active);
  const [showBuiltin, setShowBuiltin] = useState(false);
  const [issues, setIssues] = useState<PromptIssue[]>(template.issues);
  const [saving, setSaving] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);

  const dropped = overridden || draft !== template.active ? droppedSlots(template.builtin, draft) : [];
  const misspelled = draft !== template.active ? unknownSlots(template.builtin, draft) : [];
  const blank = draft.trim().length === 0;
  const dirty = draft !== template.active;

  async function handleSave() {
    setSaving(true);
    try {
      // 后端不拦任何改写，返回的 issues 就是「它会做什么」的权威结论。
      const returned = await savePromptTemplate(template.id, draft);
      setIssues(returned);
      toast.success(`「${template.title}」的改写已保存，下一次开新故事 / 切换会话时生效。`);
      await onReload();
    } catch (error) {
      toast.error(`保存「${template.title}」失败：${String(error)}`);
    } finally {
      setSaving(false);
    }
  }

  async function handleReset() {
    setConfirmReset(false);
    try {
      await resetPromptTemplate(template.id);
      toast.success(`「${template.title}」已恢复默认，下一次开新故事 / 切换会话时生效。`);
      await onReload();
    } catch (error) {
      toast.error(`恢复「${template.title}」默认失败：${String(error)}`);
    }
  }

  return (
    <div className="grid gap-2" data-testid={`prompt-${template.id}`}>
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-serif text-xs font-semibold">{template.title}</span>
        <span
          className={
            overridden
              ? "rounded border px-1.5 py-0.5 text-[10px] text-foreground"
              : "rounded border border-dashed px-1.5 py-0.5 text-[10px] text-muted-foreground"
          }
        >
          {overridden ? "已改写" : "默认（未改写）"}
        </span>
        {overridden ? (
          // 指纹 = 改写文本的短 SHA-256。两段记忆是在哪一版改写下写出来的，
          // 就靠它区分 —— 所以它要显示出来，而不是只存在后端。
          <code className="text-[10px] text-muted-foreground">{template.source}</code>
        ) : null}
        <div className="ml-auto flex items-center gap-1.5">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-expanded={showBuiltin}
            onClick={() => setShowBuiltin((v) => !v)}
          >
            {showBuiltin ? "收起默认" : "查看默认"}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={!overridden || saving}
            onClick={() => setConfirmReset(true)}
          >
            <RotateCcw />
            恢复默认
          </Button>
        </div>
      </div>

      {showBuiltin ? (
        <pre className="max-h-56 overflow-auto rounded-md border bg-muted/40 p-3 text-[11px] leading-relaxed whitespace-pre-wrap">
          {template.builtin}
        </pre>
      ) : null}

      <Textarea
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        spellCheck={false}
        className="max-h-72 min-h-32 font-mono text-[11px]"
        aria-label={`编辑「${template.title}」的提示词`}
      />

      {blank && dirty ? (
        <p
          role="alert"
          className="flex items-start gap-2 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-[11px]"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-amber-600" />
          <span>
            改写是空的。空的提示词不会被使用 —— 保存后这一条会退回默认
            （后端把它当成误删文件，而不是一个决定）。
          </span>
        </p>
      ) : null}

      {dropped.length > 0 ? (
        <p
          role="alert"
          className="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-[11px]"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-destructive" />
          <span>
            这段改写里少了 {dropped.map((name) => `{%${name}%}`).join("、")}
            ：程序本来要填进去的值不会再发给模型。保存不拦你，但保存后请读一眼下面列出的后果。
          </span>
        </p>
      ) : null}

      {misspelled.length > 0 ? (
        <p
          role="alert"
          className="flex items-start gap-2 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-[11px]"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-amber-600" />
          <span>
            {misspelled.map((name) => `{%${name}%}`).join("、")} 不是这个提示词的变量，
            多半是拼错了 —— 它会原样发给模型，模型很可能照抄进输出。
          </span>
        </p>
      ) : null}

      {issues.length > 0 ? (
        <ul className="grid gap-1 rounded-md border p-2">
          {issues.map((issue, index) => (
            <li
              key={`${issue.severity}-${index}`}
              className={
                issue.severity === "high"
                  ? "text-[11px] text-destructive"
                  : "text-[11px] text-amber-600"
              }
            >
              {issue.severity === "high" ? "高风险：" : "值得看一眼："}
              {issue.message}
            </li>
          ))}
        </ul>
      ) : null}

      <div className="flex items-center gap-2">
        <Button type="button" size="sm" onClick={handleSave} disabled={saving || !dirty}>
          {saving ? "保存中…" : "保存改写"}
        </Button>
        {dirty ? (
          <span className="text-[11px] text-muted-foreground">有未保存的改动</span>
        ) : null}
      </div>

      <AlertDialog open={confirmReset} onOpenChange={setConfirmReset}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>恢复「{template.title}」的默认提示词？</AlertDialogTitle>
            <AlertDialogDescription>
              你会丢掉自己写的这一版改写（删掉
              <code>~/.config/diorama/prompts/{template.id}.txt</code>
              ），它找不回来。其他提示词的改写不受影响。下一次开新故事 / 切换会话时用默认文本。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>先留着</AlertDialogCancel>
            <AlertDialogAction onClick={handleReset}>恢复默认</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
