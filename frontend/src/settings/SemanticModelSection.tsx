import { useCallback, useEffect, useState, type ReactNode } from "react";
import {
  deleteSemanticModel,
  downloadSemanticModel,
  getSemanticDownloadState,
  getSemanticModelStatus,
  type SemanticModelSource,
  type SemanticModelStatus,
} from "../api";
import { canRelaunchOnAndroid, relaunchOnAndroid } from "../layout/androidHost";
import { Button } from "../components/ui/button";
import { useTauriEvent } from "../hooks/useTauriEvent";

type Variant = "cpu" | "gpu";

interface Progress {
  downloaded: number;
  total: number;
}

export interface SemanticModelSectionProps {
  /**
   * 所在页可见时才读状态、才订进度。
   *
   * 内容块按现有做法用 `hidden` 常驻，组件本身不保留草稿，因此不可见时
   * 不必挂载；这样只打开设置页不会触发与实验性功能无关的读取。
   */
  active?: boolean;
}

/** 体积用已落盘字节数表达；零字节时如实说体积在下载时给出。 */
function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024 * 1024) return (bytes / 1024 / 1024 / 1024).toFixed(2) + " GB";
  if (bytes >= 1024 * 1024) return (bytes / 1024 / 1024).toFixed(1) + " MB";
  if (bytes >= 1024) return (bytes / 1024).toFixed(0) + " KB";
  return bytes + " B";
}

function ErrorLine({ message }: { message: string | null }) {
  if (!message) return null;
  return (
    <p role="alert" data-testid="semantic-error" className="text-xs text-destructive">
      {message}
    </p>
  );
}

function SectionFrame({ children }: { children: ReactNode }) {
  return (
    <section data-testid="semantic-model-section" data-slot="settings-semantic-model" className="grid gap-3">
      <h3 className="font-serif text-sm font-semibold">语义召回模型</h3>
      <p className="text-xs text-muted-foreground">
        实验性功能：加载或推理失败时自动回到词法召回。
      </p>
      {children}
    </section>
  );
}

function SemanticModelPanel() {
  const [status, setStatus] = useState<SemanticModelStatus | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [variant, setVariant] = useState<Variant>("cpu");
  const [source, setSource] = useState<SemanticModelSource>("hf");
  const [downloading, setDownloading] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const refresh = useCallback(async () => {
    setLoadError(null);
    try {
      setStatus(await getSemanticModelStatus());
      //  真机 2026-12-30：下载在后台继续跑，进度却只存在组件内存里——切出去
      //  再回来，「下载了没有」无从知道。重开页面时先问后端：有下载在跑就恢复
      //  进度条；事件随后照常来刷新数字。
      const live = await getSemanticDownloadState().catch(() => null);
      setDownloading(live !== null);
      setProgress(live ? { downloaded: live.downloaded, total: live.total } : null);
    } catch {
      setStatus(null);
      setLoadError("读取语义召回模型状态失败。");
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useTauriEvent<Progress>("semantic-model-progress", (payload) => {
    setProgress(payload);
  });

  const handleDownload = async () => {
    setDownloading(true);
    setProgress(null);
    setActionError(null);
    try {
      await downloadSemanticModel(variant, source);
      await refresh();
    } catch (e) {
      //  后端给的是具体原因（网络中断 / 已有下载在进行中），照实说。
      setActionError(String(e));
    } finally {
      setDownloading(false);
      setProgress(null);
    }
  };

  const handleDelete = async () => {
    setDeleting(true);
    setActionError(null);
    try {
      await deleteSemanticModel();
      setConfirmingDelete(false);
      await refresh();
    } catch {
      setActionError("删除模型失败，操作未生效。");
    } finally {
      setDeleting(false);
    }
  };

  if (loadError) {
    return (
      <SectionFrame>
        <p role="alert" className="text-xs text-destructive">
          {loadError}
        </p>
      </SectionFrame>
    );
  }

  if (!status) {
    // UI 第二守则 #10：骨架与真实结构一致——一段主文案 + 两行说明。
    return (
      <SectionFrame>
        <div data-testid="settings-loading-skeleton" className="grid gap-3" aria-busy="true">
          <div className="h-5 w-2/3 animate-pulse rounded-md bg-muted" />
          <div className="h-4 w-1/2 animate-pulse rounded-md bg-muted" />
          <div className="h-4 w-2/5 animate-pulse rounded-md bg-muted" />
        </div>
      </SectionFrame>
    );
  }

  // 平台分支要显式：不支持的平台上连变体选择与删除都不渲染。
  if (!status.supported) {
    return (
      <SectionFrame>
        <p data-testid="semantic-unsupported" className="text-sm">
          当前平台暂不支持语义召回模型。
        </p>
      </SectionFrame>
    );
  }

  // 安卓只有一种运行时（Maven 上 onnxruntime-android 的 AAR），不给 CPU/GPU 选择。
  const android = status.platform === "android";
  const installed = status.model.installed && status.runtime.installed;
  const totalBytes = status.model.bytes + status.runtime.bytes;
  const percent =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
      : 0;

  if (downloading) {
    return (
      <SectionFrame>
        <p className="text-sm">正在下载模型与运行时…</p>
        <div
          data-testid="semantic-progress"
          role="progressbar"
          aria-valuenow={percent}
          aria-valuemin={0}
          aria-valuemax={100}
          className="h-2 w-full overflow-hidden rounded-full bg-muted"
        >
          <div className="h-full bg-primary" style={{ width: percent + "%" }} />
        </div>
        <p data-testid="semantic-progress-text" className="text-xs text-muted-foreground">
          已下载 {percent}%。
        </p>
        <ErrorLine message={actionError} />
      </SectionFrame>
    );
  }

  if (!installed) {
    const missing = !status.model.installed && !status.runtime.installed
        ? "模型与运行时未安装，现有词法召回不受影响。"
        : !status.model.installed
          ? "模型文件未齐备，现有词法召回不受影响。"
          : "运行时未安装，现有词法召回不受影响。";
    return (
      <SectionFrame>
        <p className="text-sm">{missing}</p>
        <p className="text-xs text-muted-foreground">
          来源：bge-small-zh-v1.5 的 ONNX 导出（Xenova）与 ONNX Runtime 官方发布（MIT 许可）。
        </p>
        <p className="text-xs text-muted-foreground">
          {android
            ? "体积：模型约 95 MB，运行时安装包约 29 MB，建议连 Wi-Fi 下载。"
            : "体积：模型约 95 MB，另加运行时。"}
        </p>
        <fieldset className="grid gap-2">
          <legend className="text-xs font-medium">下载源</legend>
          <label className="flex items-center gap-2 text-sm">
            <input
              type="radio"
              name="semantic-source"
              value="hf"
              data-testid="semantic-source-hf"
              checked={source === "hf"}
              onChange={() => setSource("hf")}
            />
            Hugging Face
          </label>
          <label className="flex items-center gap-2 text-sm">
            <input
              type="radio"
              name="semantic-source"
              value="hf-mirror"
              data-testid="semantic-source-mirror"
              checked={source === "hf-mirror"}
              onChange={() => setSource("hf-mirror")}
            />
            国内镜像（hf-mirror.com{android ? "、阿里云 Maven" : ""}）
          </label>
        </fieldset>
        {android ? null : (
          <fieldset className="grid gap-2">
            <legend className="text-xs font-medium">运行时版本</legend>
            <label className="flex items-center gap-2 text-sm">
              <input
                type="radio"
                name="semantic-variant"
                value="cpu"
                data-testid="semantic-variant-cpu"
                checked={variant === "cpu"}
                onChange={() => setVariant("cpu")}
              />
              CPU 版
            </label>
            <label className="flex items-center gap-2 text-sm">
              <input
                type="radio"
                name="semantic-variant"
                value="gpu"
                data-testid="semantic-variant-gpu"
                checked={variant === "gpu"}
                onChange={() => setVariant("gpu")}
              />
              GPU 版（需要对应运行时）
            </label>
          </fieldset>
        )}
        <Button type="button" size="sm" data-testid="semantic-download" onClick={() => void handleDownload()}>
          下载模型
        </Button>
        <ErrorLine message={actionError} />
      </SectionFrame>
    );
  }

  const runtimeLabel =
    status.runtime.variant === "gpu"
        ? "GPU 版"
        : status.runtime.variant === "cpu"
          ? "CPU 版"
          : "未标明版本";

  return (
    <SectionFrame>
      <p className="text-sm">版本：bge-small-zh-v1.5。</p>
      <p data-testid="semantic-active" className="text-sm">
        {status.active ? "当前已启用。" : "已安装，重启应用后启用。"}
      </p>
      {!status.active && android && canRelaunchOnAndroid() ? (
        <Button type="button" size="sm" variant="outline" data-testid="semantic-relaunch" onClick={() => relaunchOnAndroid()}>
          重启应用
        </Button>
      ) : null}
      <p className="text-xs text-muted-foreground">运行时：{runtimeLabel}。</p>
      {totalBytes > 0 ? (
        <p className="text-xs text-muted-foreground">占用：{formatBytes(totalBytes)}。</p>
      ) : null}
      {confirmingDelete ? (
        <div className="grid gap-2">
          <p data-testid="semantic-delete-warning" className="text-xs text-muted-foreground">
            删除后模型与运行时文件将从本机清除，语义召回回到词法方式。
          </p>
          <div className="flex gap-2">
            <Button
              type="button"
              size="sm"
              variant="destructive"
              data-testid="semantic-confirm-delete"
              disabled={deleting}
              onClick={() => void handleDelete()}
            >
              确认删除
            </Button>
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-testid="semantic-cancel-delete"
              onClick={() => setConfirmingDelete(false)}
            >
              取消
            </Button>
          </div>
        </div>
      ) : (
        <Button
          type="button"
          size="sm"
          variant="destructive"
          data-testid="semantic-delete"
          onClick={() => setConfirmingDelete(true)}
        >
          删除模型
        </Button>
      )}
      <ErrorLine message={actionError} />
    </SectionFrame>
  );
}

/**
 * 语义召回模型区块。
 *
 * `active` 为 false 时留空：内容块仍按 `hidden` 常驻，但数据只在真正进入
 * 这一页时才读取，事件也只在那时订阅。
 */
export function SemanticModelSection({ active = true }: SemanticModelSectionProps) {
  if (!active) return null;
  return <SemanticModelPanel />;
}
