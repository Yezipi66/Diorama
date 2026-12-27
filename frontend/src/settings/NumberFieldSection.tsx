import { useEffect, useState } from "react";
import { AlertTriangle } from "lucide-react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "../components/ui/select";
import { saveSettings, type AppSettingsDto } from "../api";
import { APPLIES_NEXT_HINT } from "./sessionLabels";

/**
 * 一个系统页里的数值旋钮集合（导演的失败重试、状态的重试间隔、对话的工具
 * 预算……）。各页字段不同但生命周期相同，收在一处避免把「草稿 → 校验 →
 * 整包回传」抄四遍 —— 抄四遍就会有一页忘了回传整包，保存时抹掉别的字段。
 *
 * 只接**已生效**的字段：一个数值出现在界面上，就必须有一个运行时读取点。
 * 写死在代码里的旋钮（step_threshold、结算等待）不进这里。
 */

export interface NumberField {
  /** DTO 上的字段名。 */
  key: keyof AppSettingsDto;
  /** 名词短语，自带单位。 */
  label: string;
  /** 说明用陈述句，点名计数对象与生效范围。 */
  hint: string;
  /** 允许的最小值。 */
  min: number;
  /** 允许的最大值；缺省不设上限。 */
  max?: number;
  /** 字段的只读标识，供测试与定位使用。 */
  testId: string;
  /** 小数旋钮（如衰减系数）。缺省按整数校验。 */
  decimal?: boolean;
  /**
   * 有值时渲染成下拉，取值只能是这里列出的码。缺省按数值旋钮处理。
   * 选项必须是后端真正区分的取值：把行为相同的两种码画成两项是假旋钮。
   */
  options?: ReadonlyArray<{ value: string; label: string }>;
}

/** 下拉字段的当前值：枚举之外的旧值归一到第一项，避免画出一个不存在的选项。 */
function optionValueOf(field: NumberField, settings: AppSettingsDto): string {
  const raw = String(settings[field.key] ?? "");
  return field.options?.some((option) => option.value === raw)
    ? raw
    : (field.options?.[0].value ?? raw);
}

export interface NumberFieldSectionProps {
  /** 字段表。标题为空时不渲染标题。 */
  title?: string;
  fields: NumberField[];
  settings: AppSettingsDto | null;
  onSaved: () => void;
  /** 保存按钮的测试标识；一页有两节时用来区分。 */
  saveTestId?: string;
}

/** 解析一个不小于 `min` 的数值；不合法返回 null，与 0 区分开。 */
function validNumber(raw: string, min: number, decimal: boolean, max?: number): number | null {
  const text = raw.trim();
  if (decimal ? !/^\d+(\.\d+)?$/.test(text) : !/^\d+$/.test(text)) return null;
  const parsed = Number(text);
  if (max !== undefined && parsed > max) return null;
  return parsed >= min ? parsed : null;
}

export function NumberFieldSection({
  title,
  fields,
  settings,
  onSaved,
  saveTestId = "number-fields-save",
}: NumberFieldSectionProps) {
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // 字段表由调用方以字面量传入，引用每次渲染都变。只按字段的键集合刷新
  // 草稿，否则用户每敲一个字符都会被「重置成已存值」。
  const fieldKey = fields.map((field) => field.key as string).join(",");
  useEffect(() => {
    if (!settings) return;
    // 只在首次拿到数据时铺一次草稿；保存后的重读换了 settings 引用，
    // 但别的页输入到一半的值不该因此被抹掉。
    setDrafts((prev) => {
      if (Object.keys(prev).length > 0) return prev;
      const next: Record<string, string> = {};
      for (const field of fields) {
        next[field.key as string] = field.options
          ? optionValueOf(field, settings)
          : String(settings[field.key] ?? "");
      }
      return next;
    });
    setError(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settings, fieldKey]);

  const textOf = (field: NumberField) =>
    drafts[field.key as string] ?? (settings ? String(settings[field.key]) : "");
  const parsedOf = (field: NumberField) =>
    validNumber(textOf(field), field.min, field.decimal ?? false, field.max);

  const problemOf = (field: NumberField): string | null => {
    if (field.options) return null;
    const text = textOf(field);
    if (text.trim() === "") return `${field.label}须填写数值。`;
    if (parsedOf(field) === null) {
      if (field.max !== undefined) {
        return `${field.label}须在 ${field.min} 到 ${field.max} 之间。`;
      }
      return field.decimal
        ? `${field.label}须为不小于 ${field.min} 的数值。`
        : `${field.label}须为不小于 ${field.min} 的整数。`;
    }
    return null;
  };

  const problems = fields.flatMap((field) => {
    const problem = problemOf(field);
    return problem ? [problem] : [];
  });

  const dirty = settings
    ? fields.some((field) =>
        field.options
          ? textOf(field) !== optionValueOf(field, settings)
          : parsedOf(field) !== null && parsedOf(field) !== settings[field.key],
      )
    : false;

  const save = async () => {
    if (!settings || problems.length > 0) return;
    setSaving(true);
    setError(null);
    try {
      const next: AppSettingsDto = { ...settings };
      for (const field of fields) {
        if (field.options) {
          (next[field.key] as string) = textOf(field);
        } else {
          (next[field.key] as number) = parsedOf(field) as number;
        }
      }
      await saveSettings(next);
      onSaved();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  if (!settings) {
    // UI 第二守则 #10：骨架屏与真实结构一致——标题 + 「标签 + 输入框」的行。
    return (
      <section data-slot={title} className="grid gap-3" aria-busy="true" data-testid="settings-loading-skeleton">
        {title ? <h3 className="font-serif text-sm font-semibold">{title}</h3> : null}
        <ul className="grid gap-4">
          {[0, 1].map((i) => (
            <li key={i} className="grid gap-1.5">
              <div className="h-4 w-20 animate-pulse rounded-md bg-muted" />
              <div className="h-9 w-full animate-pulse rounded-md bg-muted" />
            </li>
          ))}
        </ul>
      </section>
    );
  }

  return (
    <section data-slot={title} className="grid gap-4">
      {title ? <h3 className="font-serif text-sm font-semibold">{title}</h3> : null}

      <ul className="grid gap-4">
        {fields.map((field) => {
          const problem = problemOf(field);
          return (
            <li key={field.key as string} className="grid gap-1.5">
              <Label htmlFor={`field-${field.key as string}`} className="text-xs">
                {field.label}
              </Label>
              {field.options ? (
                <Select
                  value={textOf(field)}
                  onValueChange={(value) =>
                    setDrafts((prev) => ({
                      ...prev,
                      [field.key as string]: value,
                    }))
                  }
                >
                  <SelectTrigger
                    id={`field-${field.key as string}`}
                    data-testid={field.testId}
                    className="h-9 w-full text-xs"
                  >
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {field.options.map((option) => (
                      <SelectItem key={option.value} value={option.value} className="text-xs">
                        {option.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              ) : (
                <Input
                  id={`field-${field.key as string}`}
                  data-testid={field.testId}
                  inputMode="numeric"
                  autoComplete="off"
                  value={textOf(field)}
                  onChange={(event) =>
                    setDrafts((prev) => ({
                      ...prev,
                      [field.key as string]: event.target.value,
                    }))
                  }
                  aria-invalid={problem !== null}
                />
              )}
              <p className="text-caption text-muted-foreground">{field.hint}</p>
              {problem ? (
                <p role="alert" className="flex items-start gap-1.5 text-caption text-destructive">
                  <AlertTriangle className="mt-0.5 size-3 shrink-0" />
                  <span>{problem}</span>
                </p>
              ) : null}
            </li>
          );
        })}
      </ul>

      <div className="flex items-center gap-2">
        <Button
          type="button"
          size="sm"
          data-testid={saveTestId}
          disabled={!dirty || saving || problems.length > 0}
          onClick={() => void save()}
        >
          {saving ? "保存中…" : "保存"}
        </Button>
        {dirty && problems.length === 0 ? (
          <span className="text-xs text-muted-foreground">还没保存</span>
        ) : null}
        <span className="ml-auto text-caption text-muted-foreground">{APPLIES_NEXT_HINT}</span>
      </div>

      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}
    </section>
  );
}
