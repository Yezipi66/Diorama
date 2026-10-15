import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";

export interface WorldVersion {
  version: number;
  parent: number | null;
  canon: string;
  rules: string | null;
  reason: string;
  recorded_at: number;
}

export interface WorldView {
  present: boolean;
  canon: string;
  rules: string | null;
  history: WorldVersion[];
}

export function useWorldLorebook() {
  const [world, setWorld] = useState<WorldView | null>(null);
  const [canon, setCanon] = useState("");
  const [rules, setRules] = useState("");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<number | null>(null);

  const load = useCallback(async () => {
    try {
      const w = await invoke<WorldView>("get_world_lorebook");
      setWorld(w);
      setCanon(w.canon);
      setRules(w.rules ?? "");
      setError(null);
    } catch (e) {
      setError(`读取设定集失败: ${e}`);
      setWorld(null);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const save = async () => {
    if (!canon.trim() && !rules.trim()) {
      setError("设定集不能为空：没有规则的世界不是世界");
      return;
    }
    const reason = window.prompt("这次改动的说明（会记录在版本历史里）：");
    if (reason === null) return;
    setBusy(true);
    setError(null);
    try {
      const version = await invoke<number>("set_world_lorebook", {
        canon,
        rules: rules.trim() ? rules : null,
        reason,
      });
      setNotice(`已写入版本 v${version}`);
      setSelected(null);
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const revert = async () => {
    if (selected === null) return;
    const target = world?.history.find((h) => h.version === selected);
    if (!target) return;
    const reason = window.prompt(
      `把世界回退到 v${selected}？\n\n` +
        "回退是追加一个新版本，不是删除后面的版本——\n" +
        "写错的那一版仍然在历史里，这次回退本身也可以再回退。\n\n" +
        "请说明原因：",
    );
    if (reason === null) return;
    setBusy(true);
    setError(null);
    try {
      const version = await invoke<number>("revert_world_lorebook", { to: selected, reason });
      setNotice(`已回退到 v${selected} 的内容（写入新版本 v${version}）`);
      setSelected(null);
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const replay = async () => {
    setBusy(true);
    setError(null);
    try {
      await invoke("arm_world_replay");
      setNotice("已设定：下一轮会重新注入设定集");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return {
    world, canon, setCanon, rules, setRules,
    loading, busy, notice, setNotice, error, setError, selected, setSelected,
    save, revert, replay,
  };
}
