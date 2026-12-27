import { useEffect, useState } from "react";
import { Loader2, Plus, Users } from "lucide-react";
import { Button } from "../components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import { getStartupInfo, startChat, type CharacterSummaryDto } from "../api";
import { toast } from "sonner";

/**
 * 开局对话框：选玩家角色、勾角色、给个位置，然后调 start_chat。
 *
 * 在这之前界面里没有任何办法开一个对话 —— start_chat 前端零调用，
 * 于是「有内容叙事流」这件事在真机上无法发生。
 *
 * 位置不是装饰：`--characters` 的格式是 `id@realm:zone:scene:detail`，
 * 不带位置的话世界注记里的移动就永远是空的。
 */

export interface StartChatDialogProps {
  /** 开局成功后调用，让外层重新拉状态。 */
  onStarted?: () => void;
  /**
   * 初始就打开。只给截图 harness 用 —— 产品里不传，靠用户点按钮。
   * （headless 截图点不动 Radix 的 trigger，这个口子让对话框能被拍到。）
   */
  defaultOpen?: boolean;
}

/** 一个位置输入框的值，四个层级分开填。 */
interface PositionDraft {
  realm: string;
  zone: string;
  scene: string;
  detail: string;
}

const EMPTY_POSITION: PositionDraft = { realm: "", zone: "", scene: "", detail: "" };

/** 把位置草稿拼成 `realm:zone:scene:detail`；全空则返回空串（裸 id）。 */
export function formatPosition(p: PositionDraft): string {
  const parts = [p.realm, p.zone, p.scene, p.detail];
  if (parts.every((s) => s.trim() === "")) return "";
  return parts.map((s) => s.trim()).join(":");
}

/** 把一个角色和它的位置拼成 `--characters` 的一项。 */
export function characterSpec(id: string, position: PositionDraft): string {
  const pos = formatPosition(position);
  return pos === "" ? id : `${id}@${pos}`;
}

export function StartChatDialog({ onStarted, defaultOpen = false }: StartChatDialogProps) {
  const [open, setOpen] = useState(defaultOpen);
  const [loading, setLoading] = useState(false);
  const [starting, setStarting] = useState(false);
  const [info, setInfo] = useState<{
    cardsDir: string;
    store: string;
    userCards: CharacterSummaryDto[];
    characters: CharacterSummaryDto[];
  } | null>(null);

  const [userId, setUserId] = useState<string>("");
  const [selected, setSelected] = useState<Record<string, PositionDraft>>({});

  // 打开时才去读磁盘：这是「开局前」的状态，读一次就够。
  useEffect(() => {
    if (!open || info) return;
    setLoading(true);
    void getStartupInfo()
      .then((dto) => {
        setInfo({
          cardsDir: dto.cards_dir,
          store: dto.store,
          userCards: dto.user_cards ?? [],
          characters: dto.characters ?? [],
        });
        if (dto.user_cards?.length) setUserId(dto.user_cards[0].character_id);
      })
      .catch((e) => toast.error(`读取角色失败：${String(e)}`))
      .finally(() => setLoading(false));
  }, [open, info]);

  const toggle = (id: string) => {
    setSelected((prev) => {
      const next = { ...prev };
      if (id in next) delete next[id];
      else next[id] = { ...EMPTY_POSITION };
      return next;
    });
  };

  const setPosition = (id: string, field: keyof PositionDraft, value: string) => {
    setSelected((prev) => ({ ...prev, [id]: { ...prev[id], [field]: value } }));
  };

  const chosenIds = Object.keys(selected);

  const begin = async () => {
    if (!info) return;
    if (!userId) {
      toast.error("先选一个玩家角色");
      return;
    }
    if (chosenIds.length === 0) {
      toast.error("至少选一个角色");
      return;
    }
    setStarting(true);
    try {
      await startChat({
        store: info.store,
        session: "", // 空 = --new，开一个新故事
        user: userId,
        characters: chosenIds.map((id) => characterSpec(id, selected[id])),
        cards_dir: info.cardsDir,
        // 不传 window：这个数只有一个来源（设置 › 对话 › 上下文窗口 /
        // DIORAMA_HISTORY_WINDOW）。写死 20 在这里，等于把设置页那个控件
        // 变成摆设 —— 后端优先用命令行给的值，`Some(20)` 会盖住设置。
      });
      toast.success("世界已创建");
      setOpen(false);
      onStarted?.();
    } catch (e) {
      toast.error(`新建世界失败：${String(e)}`);
    } finally {
      setStarting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <Button variant="outline" size="sm" className="gap-1.5">
          <Plus className="h-3.5 w-3.5" />
          新建世界
        </Button>
      </DialogTrigger>
      <DialogContent className="flex max-w-lg flex-col overflow-hidden">
        <DialogHeader>
          <DialogTitle>新建世界</DialogTitle>
          <DialogDescription>
            选一个玩家角色，再勾选要出场的角色。位置可以不填。
          </DialogDescription>
        </DialogHeader>
        {/* 角色多时（每个勾选后还展开四个位置输入框）只让正文滚：
            滚 DialogContent 本身会把右上角的关闭按钮一起滚走。 */}
        <div className="-mx-6 flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-6">
        {loading ? (
          // UI 第二守则 #10：骨架与真实结构一致——分组标签 + 可勾选行。
          <div className="space-y-4 py-1" aria-busy="true" data-testid="start-chat-skeleton">
            <div className="space-y-2">
              <div className="h-4 w-16 animate-pulse rounded-md bg-muted" />
              <div className="flex flex-wrap gap-1.5">
                {[0, 1, 2].map((i) => (
                  <div key={i} className="h-8 w-20 animate-pulse rounded-md bg-muted" />
                ))}
              </div>
            </div>
            <div className="space-y-2">
              <div className="h-4 w-20 animate-pulse rounded-md bg-muted" />
              {[0, 1].map((i) => (
                <div key={i} className="h-9 w-full animate-pulse rounded-md bg-muted" />
              ))}
            </div>
          </div>
        ) : (
          <div className="space-y-4 py-1">
            <div className="space-y-2">
              <Label>我扮演</Label>
              <div className="flex flex-wrap gap-1.5">
                {(info?.userCards ?? []).map((c) => (
                  <Button
                    key={c.character_id}
                    type="button"
                    size="sm"
                    variant={userId === c.character_id ? "default" : "outline"}
                    onClick={() => setUserId(c.character_id)}
                  >
                    {c.name}
                  </Button>
                ))}
                {(info?.userCards ?? []).length === 0 ? (
                  <p className="text-xs text-muted-foreground">
                    没有玩家角色卡（<code>user_</code> 前缀）
                  </p>
                ) : null}
              </div>
            </div>

            <div className="space-y-2">
              <Label className="flex items-center gap-1.5">
                <Users className="h-3.5 w-3.5" />
                出场角色
              </Label>
              <div className="space-y-2">
                {(info?.characters ?? []).map((c) => {
                  const on = c.character_id in selected;
                  return (
                    <div key={c.character_id} className="space-y-1.5">
                      <Button
                        type="button"
                        size="sm"
                        variant={on ? "default" : "outline"}
                        onClick={() => toggle(c.character_id)}
                        className="justify-start"
                      >
                        {c.name}
                        <span className="ml-1.5 text-micro opacity-60">{c.species}</span>
                      </Button>
                      {on ? (
                        <div className="grid grid-cols-4 gap-1.5 pl-1">
                          {(["realm", "zone", "scene", "detail"] as const).map((f) => (
                            <Input
                              key={f}
                              value={selected[c.character_id][f]}
                              onChange={(e) => setPosition(c.character_id, f, e.target.value)}
                              placeholder={
                                { realm: "界", zone: "地", scene: "场", detail: "处" }[f]
                              }
                              className="h-7 text-xs"
                            />
                          ))}
                        </div>
                      ) : null}
                    </div>
                  );
                })}
                {(info?.characters ?? []).length === 0 ? (
                  <p className="text-xs text-muted-foreground">没有可用的角色卡</p>
                ) : null}
              </div>
            </div>
          </div>
        )}

        </div>
        <DialogFooter>
          <Button variant="ghost" onClick={() => setOpen(false)} disabled={starting}>
            取消
          </Button>
          <Button onClick={() => void begin()} disabled={starting || loading}>
            {starting ? <Loader2 className="h-4 w-4 animate-spin" /> : null}
            开始
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
