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
import {
  resetPromptTemplate,
  savePromptTemplate,
  type PromptIssue,
  type PromptTemplate,
} from "../api";
import { droppedSlots, unknownSlots } from "./slotsIn";
import { APPLIES_NEXT_HINT } from "./sessionLabels";
import { toast } from "sonner";
import { SkeletonList } from "../components/skeleton/Skeleton";

/**
 * 模型设置页里的 Prompt 模板可编辑。
 *
 * 全部提示词收在设置页「高级」一页（2026-12-11 作者要求），按后端带的 `lane`
 * 分组折叠，组的顺序与导航里的模型通道一致。
 *
 * # 三个动作，一个都不能少
 *
 * 1. **看默认** —— 内置原文一直收在「查看默认」里，随时能和改写并排看。
 * 2. **改写并保存** —— 写到 `<config_dir>/prompts/<id>.txt`（后端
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
  /** 配置根的真实路径；null = 还没取到，此时不显示具体路径。 */
  configDir?: string | null;
  /** `list_prompt_templates` 的结果。 */
  templates: PromptTemplate[];
  loading: boolean;
  /** 保存 / 恢复之后重新拉一遍列表（让界面显示盘上的真实状态）。 */
  onReload: () => Promise<void> | void;
}

/** 「高级」页按模型通道分组，顺序与设置页导航一致。 */
export const PROMPT_LANE_GROUPS: ReadonlyArray<{
  lane: PromptTemplate["lane"];
  label: string;
}> = [
  { lane: "chat", label: "对话" },
  { lane: "director", label: "导演" },
  { lane: "state", label: "状态" },
  { lane: "write", label: "写入" },
  { lane: "card", label: "角色与立绘" },
];

export function PromptSection({
  configDir,
  templates,
  loading,
  onReload,
}: PromptSectionProps) {
  return (
    <section aria-labelledby="prompts-heading" className="grid gap-3">
      <h3 id="prompts-heading" className="font-serif text-sm font-semibold">
        提示词模板
      </h3>

      <p className="rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-xs leading-relaxed">
        <AlertTriangle className="mr-1 inline size-3.5 text-warning" />
        <strong className="text-foreground">
          提示词直接决定模型如何判断、如何说话。
        </strong>
        改错了<strong className="text-foreground">不会报错</strong>，
        只会让故事逐渐偏离。保存不会被拦截；如果修改后缺少 {"{%变量%}"}
        ，下方会立即提示。保存后
        <strong className="text-foreground">{APPLIES_NEXT_HINT}</strong>
        ，当前对话仍使用开始对话时的版本；AI
        建世界、代写玩家回复与台词改写下一次使用时就换成新版本。
      </p>

      {templates.length === 0 && loading ? (
        <SkeletonList rows={3} testId="prompt-templates-skeleton" className="grid gap-2" rowClassName="rounded-md border p-3" />
      ) : templates.length === 0 ? (
        <p className="text-xs text-muted-foreground">没有可编辑的提示词。</p>
      ) : (
        <div className="grid gap-2">
          {PROMPT_LANE_GROUPS.map(({ lane, label }) => {
            const group = templates.filter(
              (template) => template.lane === lane,
            );
            if (group.length === 0) return null;
            const changed = group.filter(
              (template) => template.source !== "builtin",
            ).length;
            return (
              // 按通道折叠：二十多个编辑框摊在一页上，手机上翻不到底。
              <details
                key={lane}
                data-testid={`prompt-group-${lane}`}
                className="rounded-md border border-border-hairline"
              >
                <summary className="cursor-pointer select-none px-3 py-2 text-sm font-medium">
                  {label}
                  <span className="ml-2 text-xs font-normal text-muted-foreground">
                    {group.length} 条
                    {changed > 0 ? `，已改写 ${changed} 条` : ""}
                  </span>
                </summary>
                <ul className="grid gap-2 border-t border-border-hairline px-3 py-3">
                  {group.map((template) => (
                    // key 带上 source：保存 / 恢复之后 source 会变，条目重新挂载，
                    // 编辑框回到「盘上现在这一版」—— 不会把上一次的草稿留在界面上。
                    <li key={`${template.id}:${template.source}`}>
                      <PromptEditor
                        template={template}
                        configDir={configDir}
                        onReload={onReload}
                      />
                    </li>
                  ))}
                </ul>
              </details>
            );
          })}
        </div>
      )}
    </section>
  );
}

function PromptEditor({
  template,
  configDir,
  onReload,
}: {
  template: PromptTemplate;
  configDir?: string | null;
  onReload: () => Promise<void> | void;
}) {
  const overridden = template.source !== "builtin";
  const [draft, setDraft] = useState(template.active);
  const [showBuiltin, setShowBuiltin] = useState(false);
  const [issues, setIssues] = useState<PromptIssue[]>(template.issues);
  const [saving, setSaving] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);

  const dropped =
    overridden || draft !== template.active
      ? droppedSlots(template.builtin, draft)
      : [];
  const misspelled =
    draft !== template.active ? unknownSlots(template.builtin, draft) : [];
  const blank = draft.trim().length === 0;
  const dirty = draft !== template.active;

  async function handleSave() {
    setSaving(true);
    try {
      // 后端不拦任何改写，返回的 issues 就是「它会做什么」的权威结论。
      const returned = await savePromptTemplate(template.id, draft);
      setIssues(returned);
      toast.success(`「${template.title}」已保存，${APPLIES_NEXT_HINT}。`);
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
      toast.success(`「${template.title}」已恢复默认，${APPLIES_NEXT_HINT}。`);
      await onReload();
    } catch (error) {
      toast.error(`「${template.title}」恢复默认失败：${String(error)}`);
    }
  }

  return (
    // 每条模板再折一层：编辑框自带滚动，手机上两三个展开的编辑框就占满一屏，
    // 手指落在编辑框里只滚编辑框，页面翻不到后面的模板。收起时只剩标题一行。
    <details
      className="group rounded-md border border-border-hairline"
      data-testid={`prompt-${template.id}`}
    >
      <summary className="flex cursor-pointer select-none flex-wrap items-center gap-2 px-2 py-2">
        <span className="font-serif text-xs font-semibold">
          {template.title}
        </span>
        <span
          className={
            overridden
              ? "rounded border px-1.5 py-0.5 text-micro text-foreground"
              : "rounded border border-dashed px-1.5 py-0.5 text-micro text-muted-foreground"
          }
        >
          {overridden ? "已修改" : "默认"}
        </span>
        {overridden ? (
          // 指纹 = 改写文本的短 SHA-256。两段记忆是在哪一版改写下写出来的，
          // 就靠它区分 —— 所以它要显示出来，而不是只存在后端。
          <code className="text-micro text-muted-foreground">
            {template.source.replace(/^override:/, "")}
          </code>
        ) : null}
        {dirty ? (
          <span className="text-micro text-muted-foreground">未保存</span>
        ) : null}
      </summary>
      <div className="grid gap-2 border-t border-border-hairline px-2 py-2">
        <div className="flex items-center justify-end gap-1.5">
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

        {showBuiltin ? (
          <pre className="max-h-56 overflow-auto rounded-md border bg-muted/40 p-3 text-caption leading-relaxed whitespace-pre-wrap">
            {template.builtin}
          </pre>
        ) : null}

        <Textarea
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          spellCheck={false}
          className="max-h-[40dvh] min-h-32 overscroll-auto font-mono text-caption sm:max-h-72"
          aria-label={`编辑「${template.title}」的提示词`}
        />

        {blank && dirty ? (
          <p
            role="alert"
            className="flex items-start gap-2 rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-caption"
          >
            <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-warning" />
            <span>内容为空。保存后将使用默认提示词。</span>
          </p>
        ) : null}

        {dropped.length > 0 ? (
          <p
            role="alert"
            className="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive-soft px-3 py-2 text-caption"
          >
            <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-destructive" />
            <span>
              缺少 {dropped.map((name) => `{%${name}%}`).join("、")}
              ，对应的内容将不会发送给模型。仍可保存，请先查看下方列出的影响。
            </span>
          </p>
        ) : null}

        {misspelled.length > 0 ? (
          <p
            role="alert"
            className="flex items-start gap-2 rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-caption"
          >
            <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-warning" />
            <span>
              {misspelled.map((name) => `{%${name}%}`).join("、")}{" "}
              不是此提示词可用的变量，
              可能拼写有误。它会按原文发送给模型，可能出现在输出中。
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
                    ? "text-caption text-destructive"
                    : "text-caption text-warning"
                }
              >
                {issue.severity === "high" ? "高风险：" : "提示："}
                {issue.message}
              </li>
            ))}
          </ul>
        ) : null}

        <div className="flex items-center gap-2">
          <Button
            type="button"
            size="sm"
            onClick={handleSave}
            disabled={saving || !dirty}
          >
            {saving ? "保存中…" : "保存"}
          </Button>
          {dirty ? (
            <span className="text-caption text-muted-foreground">
              有未保存的修改
            </span>
          ) : null}
        </div>

        <AlertDialog open={confirmReset} onOpenChange={setConfirmReset}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                恢复「{template.title}」的默认提示词
              </AlertDialogTitle>
              <AlertDialogDescription>
                对该提示词的修改将被删除，无法恢复（ 配置目录下的{" "}
                <code>prompts/{template.id}.txt</code>
                {configDir ? (
                  <>
                    （位于 <code>{configDir}</code>）
                  </>
                ) : null}
                ）。其他提示词不受影响。新建世界或切换世界时使用默认版本。
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>取消</AlertDialogCancel>
              <AlertDialogAction onClick={handleReset}>
                恢复默认
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </div>
    </details>
  );
}
